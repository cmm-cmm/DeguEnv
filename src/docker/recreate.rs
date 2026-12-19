//! Rebuilds `docker create` arguments from `docker container inspect`.
//!
//! Values that the container inherited from its image (environment, command,
//! labels, healthcheck…) are left out, so the new container picks up the new
//! image's defaults instead of freezing the old ones. Settings the CLI cannot
//! reproduce make the update unsafe and are reported instead of guessed.

use serde_json::{Map, Value};
use std::{collections::BTreeSet, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateSpec {
    /// `docker create …` for the replacement container.
    pub create: Vec<String>,
    /// `docker network connect …` for every extra network.
    pub connect: Vec<Vec<String>>,
    /// Seconds `docker stop` waits before killing the old container.
    pub stop_timeout: u64,
    /// How long to wait for the healthcheck to pass.
    pub health_timeout: Duration,
}

const DEFAULT_SHM: u64 = 64 * 1024 * 1024;

struct Builder {
    args: Vec<String>,
}

impl Builder {
    fn flag(&mut self, name: &str) {
        self.args.push(name.into());
    }

    fn opt(&mut self, name: &str, value: impl Into<String>) {
        self.args.push(name.into());
        self.args.push(value.into());
    }
}

fn get<'a>(value: &'a Value, pointer: &str) -> &'a Value {
    value.pointer(pointer).unwrap_or(&Value::Null)
}

fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    get(value, pointer).as_str().unwrap_or_default()
}

fn list(value: &Value, pointer: &str) -> Vec<String> {
    get(value, pointer)
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn object<'a>(value: &'a Value, pointer: &str) -> Option<&'a Map<String, Value>> {
    get(value, pointer).as_object()
}

fn number(value: &Value, pointer: &str) -> i64 {
    get(value, pointer).as_i64().unwrap_or_default()
}

fn truthy(value: &Value, pointer: &str) -> bool {
    get(value, pointer).as_bool().unwrap_or(false)
}

/// `null`, `[]`, `{}`, `""`, `0` and `false` all mean "not set".
fn unset(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(flag) => !flag,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(items) => items.is_empty(),
    }
}

/// Go duration for nanoseconds (`30s`, `1500ms`).
fn duration(nanos: i64) -> String {
    if nanos % 1_000_000_000 == 0 {
        format!("{}s", nanos / 1_000_000_000)
    } else {
        format!("{}ms", nanos / 1_000_000)
    }
}

pub fn create_spec(container: &Value, image: &Value) -> Result<CreateSpec, String> {
    let host = get(container, "/HostConfig");
    if truthy(host, "/AutoRemove") {
        return Err("Container dùng --rm (tự xóa khi dừng); hãy tạo lại thủ công.".into());
    }
    let name = text(container, "/Name").trim_start_matches('/').to_owned();
    if name.is_empty() {
        return Err("Container không có tên.".into());
    }
    let reference = text(container, "/Config/Image");
    if reference.is_empty() {
        return Err("Container không có tên image.".into());
    }
    let mut unsupported = Vec::new();
    for (pointer, label) in [
        ("/HostConfig/StorageOpt", "storage-opt"),
        ("/HostConfig/DeviceCgroupRules", "device-cgroup-rule"),
        ("/HostConfig/BlkioWeight", "blkio-weight"),
        ("/HostConfig/BlkioWeightDevice", "blkio-weight-device"),
        ("/HostConfig/BlkioDeviceReadBps", "device-read-bps"),
        ("/HostConfig/BlkioDeviceWriteBps", "device-write-bps"),
        ("/HostConfig/BlkioDeviceReadIOps", "device-read-iops"),
        ("/HostConfig/BlkioDeviceWriteIOps", "device-write-iops"),
        ("/HostConfig/CpuRealtimePeriod", "cpu-rt-period"),
        ("/HostConfig/CpuRealtimeRuntime", "cpu-rt-runtime"),
        ("/HostConfig/KernelMemoryTCP", "kernel-memory-tcp"),
        ("/HostConfig/Annotations", "annotation"),
    ] {
        if !unset(get(container, pointer)) {
            unsupported.push(label);
        }
    }
    let mut out = Builder { args: Vec::new() };
    out.args.extend(["docker".into(), "create".into()]);
    out.opt("--name", &name);

    // --- Config ---------------------------------------------------------
    let config = get(container, "/Config");
    let base = get(image, "/Config");
    let id = text(container, "/Id");
    let hostname = text(config, "/Hostname");
    let mode = text(host, "/NetworkMode");
    let shares_host = mode == "host" || mode.starts_with("container:");
    if !hostname.is_empty() && !id.starts_with(hostname) && !shares_host {
        out.opt("--hostname", hostname);
    }
    let domain = text(config, "/Domainname");
    if !domain.is_empty() {
        out.opt("--domainname", domain);
    }
    let user = text(config, "/User");
    if user != text(base, "/User") {
        out.opt("--user", user);
    }
    let workdir = text(config, "/WorkingDir");
    if workdir != text(base, "/WorkingDir") && !workdir.is_empty() {
        out.opt("--workdir", workdir);
    }
    let image_env: BTreeSet<String> = list(base, "/Env").into_iter().collect();
    for entry in list(config, "/Env") {
        if !image_env.contains(&entry) {
            out.opt("--env", entry);
        }
    }
    let image_labels = object(base, "/Labels");
    if let Some(labels) = object(config, "/Labels") {
        for (key, value) in labels {
            if image_labels.and_then(|labels| labels.get(key)) != Some(value) {
                out.opt(
                    "--label",
                    format!("{key}={}", value.as_str().unwrap_or_default()),
                );
            }
        }
    }
    let image_ports = object(base, "/ExposedPorts");
    if let Some(ports) = object(config, "/ExposedPorts") {
        let published = object(host, "/PortBindings");
        for port in ports.keys() {
            let from_image = image_ports.is_some_and(|ports| ports.contains_key(port));
            let from_publish = published.is_some_and(|ports| ports.contains_key(port));
            if !from_image && !from_publish {
                out.opt("--expose", port);
            }
        }
    }
    if truthy(config, "/Tty") {
        out.flag("--tty");
    }
    if truthy(config, "/OpenStdin") {
        out.flag("--interactive");
    }
    let signal = text(config, "/StopSignal");
    if !signal.is_empty() && signal != text(base, "/StopSignal") {
        out.opt("--stop-signal", signal);
    }
    let stop_timeout = get(config, "/StopTimeout").as_u64();
    if let Some(seconds) = stop_timeout {
        out.opt("--stop-timeout", seconds.to_string());
    }
    let mac = text(config, "/MacAddress");
    if !mac.is_empty() {
        out.opt("--mac-address", mac);
    }
    let health = get(config, "/Healthcheck");
    let mut health_timeout = Duration::from_secs(90);
    if !unset(health) && health != get(base, "/Healthcheck") {
        let test = list(health, "/Test");
        match test.first().map(String::as_str) {
            Some("NONE") => out.flag("--no-healthcheck"),
            Some("CMD-SHELL") if test.len() == 2 => out.opt("--health-cmd", &test[1]),
            None => {}
            Some(_) => unsupported.push("healthcheck dạng exec"),
        }
        for (key, flag) in [
            ("/Interval", "--health-interval"),
            ("/Timeout", "--health-timeout"),
            ("/StartPeriod", "--health-start-period"),
            ("/StartInterval", "--health-start-interval"),
        ] {
            let nanos = number(health, key);
            if nanos > 0 {
                out.opt(flag, duration(nanos));
            }
        }
        let retries = number(health, "/Retries");
        if retries > 0 {
            out.opt("--health-retries", retries.to_string());
        }
    }
    // Give slow healthchecks time: start period plus a few intervals.
    let effective = if unset(health) {
        get(base, "/Healthcheck")
    } else {
        health
    };
    let start = number(effective, "/StartPeriod").max(0) as u64;
    let interval = number(effective, "/Interval").max(0) as u64;
    let retries = number(effective, "/Retries").max(0) as u64;
    if start + interval > 0 {
        let wait =
            Duration::from_nanos(start + interval.max(30_000_000_000) * (retries.max(3) + 1));
        health_timeout = health_timeout.max(wait).min(Duration::from_secs(600));
    }

    // --- Entrypoint and command ----------------------------------------
    let entrypoint = get(config, "/Entrypoint");
    let cmd = get(config, "/Cmd");
    let entrypoint_changed = entrypoint != get(base, "/Entrypoint");
    let mut trailing: Vec<String> = Vec::new();
    if entrypoint_changed {
        let parts = list(config, "/Entrypoint");
        match parts.split_first() {
            None => out.opt("--entrypoint", ""),
            Some((first, rest)) => {
                out.opt("--entrypoint", first);
                trailing.extend(rest.iter().cloned());
            }
        }
        // `--entrypoint` drops the image's command, so always pass it.
        trailing.extend(list(config, "/Cmd"));
    } else if cmd != get(base, "/Cmd") {
        if unset(cmd) {
            unsupported.push("command rỗng thay cho command của image");
        }
        trailing.extend(list(config, "/Cmd"));
    }

    // --- HostConfig ------------------------------------------------------
    for bind in list(host, "/Binds") {
        out.opt("--volume", bind);
    }
    let mut covered: BTreeSet<String> = BTreeSet::new();
    if let Some(mounts) = get(host, "/Mounts").as_array() {
        for mount in mounts {
            match mount_flag(mount) {
                Ok(flag) => {
                    covered.insert(text(mount, "/Target").to_owned());
                    out.opt("--mount", flag);
                }
                Err(reason) => unsupported.push(reason),
            }
        }
    }
    let binds = list(host, "/Binds");
    if let Some(mounts) = get(container, "/Mounts").as_array() {
        for mount in mounts {
            let destination = text(mount, "/Destination");
            if text(mount, "/Type") != "volume" || covered.contains(destination) {
                continue;
            }
            let in_binds = binds.iter().any(|bind| {
                bind.ends_with(&format!(":{destination}"))
                    || bind.contains(&format!(":{destination}:"))
            });
            if in_binds {
                continue;
            }
            let volume = text(mount, "/Name");
            if volume.is_empty() {
                unsupported.push("volume không có tên");
                continue;
            }
            // Anonymous and image-declared volumes: reattach them by name so
            // the data stays with the service.
            let mut flag = format!("{volume}:{destination}");
            if !truthy(mount, "/RW") {
                flag.push_str(":ro");
            }
            out.opt("--volume", flag);
        }
    }
    if let Some(tmpfs) = object(host, "/Tmpfs") {
        for (path, options) in tmpfs {
            let options = options.as_str().unwrap_or_default();
            out.opt(
                "--tmpfs",
                if options.is_empty() {
                    path.clone()
                } else {
                    format!("{path}:{options}")
                },
            );
        }
    }
    for from in list(host, "/VolumesFrom") {
        out.opt("--volumes-from", from);
    }
    if let Some(ports) = object(host, "/PortBindings") {
        for (port, bindings) in ports {
            let bindings = bindings.as_array().cloned().unwrap_or_default();
            if bindings.is_empty() {
                out.opt("--publish", port);
            }
            for binding in bindings {
                let ip = text(&binding, "/HostIp");
                let host_port = text(&binding, "/HostPort");
                let ip = if ip.contains(':') {
                    format!("[{ip}]")
                } else {
                    ip.to_owned()
                };
                out.opt(
                    "--publish",
                    match (ip.is_empty(), host_port.is_empty()) {
                        (true, true) => port.clone(),
                        (true, false) => format!("{host_port}:{port}"),
                        (false, _) => format!("{ip}:{host_port}:{port}"),
                    },
                );
            }
        }
    }
    if truthy(host, "/PublishAllPorts") {
        out.flag("--publish-all");
    }
    let restart = text(host, "/RestartPolicy/Name");
    if !restart.is_empty() && restart != "no" {
        let retries = number(host, "/RestartPolicy/MaximumRetryCount");
        out.opt(
            "--restart",
            if restart == "on-failure" && retries > 0 {
                format!("{restart}:{retries}")
            } else {
                restart.to_owned()
            },
        );
    }
    for (pointer, flag) in [
        ("/Privileged", "--privileged"),
        ("/ReadonlyRootfs", "--read-only"),
        ("/OomKillDisable", "--oom-kill-disable"),
        ("/Init", "--init"),
    ] {
        if truthy(host, pointer) {
            out.flag(flag);
        }
    }
    for (pointer, flag) in [
        ("/CapAdd", "--cap-add"),
        ("/CapDrop", "--cap-drop"),
        ("/SecurityOpt", "--security-opt"),
        ("/ExtraHosts", "--add-host"),
        ("/Dns", "--dns"),
        ("/DnsSearch", "--dns-search"),
        ("/DnsOptions", "--dns-option"),
        ("/GroupAdd", "--group-add"),
    ] {
        for value in list(host, pointer) {
            out.opt(flag, value);
        }
    }
    if let Some(devices) = get(host, "/Devices").as_array() {
        for device in devices {
            let host_path = text(device, "/PathOnHost");
            let target = text(device, "/PathInContainer");
            let permissions = text(device, "/CgroupPermissions");
            let mut flag = host_path.to_owned();
            if !target.is_empty() && (target != host_path || permissions != "rwm") {
                flag.push(':');
                flag.push_str(target);
            }
            if !permissions.is_empty() && permissions != "rwm" {
                flag.push(':');
                flag.push_str(permissions);
            }
            out.opt("--device", flag);
        }
    }
    if let Some(requests) = get(host, "/DeviceRequests").as_array() {
        for request in requests {
            let all_gpus = number(request, "/Count") == -1
                && get(request, "/Capabilities")
                    .as_array()
                    .is_some_and(|sets| {
                        sets.iter().any(|set| {
                            set.as_array()
                                .is_some_and(|caps| caps.iter().any(|c| c == "gpu"))
                        })
                    });
            if all_gpus && unset(get(request, "/DeviceIDs")) {
                out.opt("--gpus", "all");
            } else {
                unsupported.push("gpus theo thiết bị");
            }
        }
    }
    for (pointer, flag, defaults) in [
        ("/IpcMode", "--ipc", &["", "private", "shareable"][..]),
        ("/PidMode", "--pid", &[""][..]),
        ("/UTSMode", "--uts", &[""][..]),
        ("/UsernsMode", "--userns", &[""][..]),
        ("/Runtime", "--runtime", &["", "runc"][..]),
        ("/Isolation", "--isolation", &["", "default"][..]),
        ("/CgroupParent", "--cgroup-parent", &[""][..]),
        ("/CpusetCpus", "--cpuset-cpus", &[""][..]),
        ("/CpusetMems", "--cpuset-mems", &[""][..]),
    ] {
        let value = text(host, pointer);
        if !defaults.contains(&value) {
            out.opt(flag, value);
        }
    }
    for (pointer, flag) in [
        ("/Memory", "--memory"),
        ("/MemoryReservation", "--memory-reservation"),
        ("/CpuShares", "--cpu-shares"),
        ("/CpuQuota", "--cpu-quota"),
        ("/CpuPeriod", "--cpu-period"),
        ("/OomScoreAdj", "--oom-score-adj"),
    ] {
        let value = number(host, pointer);
        if value != 0 {
            out.opt(flag, value.to_string());
        }
    }
    let swap = number(host, "/MemorySwap");
    if swap != 0 && number(host, "/Memory") > 0 {
        out.opt("--memory-swap", swap.to_string());
    }
    let pids = number(host, "/PidsLimit");
    if pids > 0 {
        out.opt("--pids-limit", pids.to_string());
    }
    let cpus = number(host, "/NanoCpus");
    if cpus > 0 {
        let whole = cpus / 1_000_000_000;
        let fraction = cpus % 1_000_000_000;
        out.opt(
            "--cpus",
            if fraction == 0 {
                whole.to_string()
            } else {
                format!("{whole}.{}", format!("{fraction:09}").trim_end_matches('0'))
            },
        );
    }
    let shm = get(host, "/ShmSize").as_u64().unwrap_or(0);
    if shm != 0 && shm != DEFAULT_SHM {
        out.opt("--shm-size", shm.to_string());
    }
    if let Some(sysctls) = object(host, "/Sysctls") {
        for (key, value) in sysctls {
            out.opt(
                "--sysctl",
                format!("{key}={}", value.as_str().unwrap_or_default()),
            );
        }
    }
    if let Some(limits) = get(host, "/Ulimits").as_array() {
        for limit in limits {
            out.opt(
                "--ulimit",
                format!(
                    "{}={}:{}",
                    text(limit, "/Name"),
                    number(limit, "/Soft"),
                    number(limit, "/Hard")
                ),
            );
        }
    }
    let log_driver = text(host, "/LogConfig/Type");
    let log_options = object(host, "/LogConfig/Config").filter(|options| !options.is_empty());
    // json-file is the daemon default; repeat it only when it has options.
    if !log_driver.is_empty() && (log_driver != "json-file" || log_options.is_some()) {
        out.opt("--log-driver", log_driver);
        if let Some(options) = log_options {
            for (key, value) in options {
                out.opt(
                    "--log-opt",
                    format!("{key}={}", value.as_str().unwrap_or_default()),
                );
            }
        }
    }
    for link in list(host, "/Links") {
        // "/db:/web/database" → "db:database"
        let (target, alias) = link.split_once(':').unwrap_or((&link, ""));
        let alias = alias.rsplit('/').next().unwrap_or(alias);
        out.opt(
            "--link",
            format!("{}:{alias}", target.trim_start_matches('/')),
        );
    }

    // --- Networks --------------------------------------------------------
    let short_id = &id[..id.len().min(12)];
    let networks = object(container, "/NetworkSettings/Networks");
    let aliases = |network: &Value| -> Vec<String> {
        list(network, "/Aliases")
            .into_iter()
            .filter(|alias| alias != short_id && alias != &name && !id.starts_with(alias.as_str()))
            .collect()
    };
    let mut connect = Vec::new();
    let primary = match mode {
        "" | "default" | "bridge" => "bridge",
        other => other,
    };
    if !matches!(mode, "" | "default" | "bridge") {
        out.opt("--network", mode);
    }
    let attachable = !(primary == "host"
        || primary == "none"
        || primary.starts_with("container:")
        || primary.starts_with("service:"));
    if attachable && let Some(networks) = networks {
        for (network_name, network) in networks {
            let ipv4 = text(network, "/IPAMConfig/IPv4Address");
            let ipv6 = text(network, "/IPAMConfig/IPv6Address");
            let aliases = aliases(network);
            if network_name == primary {
                for alias in aliases {
                    out.opt("--network-alias", alias);
                }
                if !ipv4.is_empty() {
                    out.opt("--ip", ipv4);
                }
                if !ipv6.is_empty() {
                    out.opt("--ip6", ipv6);
                }
            } else {
                let mut command = vec!["docker".to_owned(), "network".into(), "connect".into()];
                for alias in aliases {
                    command.extend(["--alias".into(), alias]);
                }
                if !ipv4.is_empty() {
                    command.extend(["--ip".into(), ipv4.into()]);
                }
                if !ipv6.is_empty() {
                    command.extend(["--ip6".into(), ipv6.into()]);
                }
                command.extend([network_name.clone(), name.clone()]);
                connect.push(command);
            }
        }
    }

    if !unsupported.is_empty() {
        unsupported.sort_unstable();
        unsupported.dedup();
        return Err(format!(
            "DeguEnv chưa tạo lại được container có thiết lập: {}",
            unsupported.join(", ")
        ));
    }
    out.args.push(reference.to_owned());
    out.args.extend(trailing);
    Ok(CreateSpec {
        create: out.args,
        connect,
        stop_timeout: stop_timeout.unwrap_or(10),
        health_timeout,
    })
}

fn mount_flag(mount: &Value) -> Result<String, &'static str> {
    let kind = text(mount, "/Type");
    let target = text(mount, "/Target");
    let source = text(mount, "/Source");
    let mut parts = vec![format!("type={kind}")];
    match kind {
        "bind" | "volume" => {
            if !source.is_empty() {
                parts.push(format!("source={source}"));
            }
        }
        "tmpfs" => {}
        _ => return Err("mount không phải bind/volume/tmpfs"),
    }
    parts.push(format!("target={target}"));
    if truthy(mount, "/ReadOnly") {
        parts.push("readonly".into());
    }
    let bind = get(mount, "/BindOptions");
    let propagation = text(bind, "/Propagation");
    if !propagation.is_empty() {
        parts.push(format!("bind-propagation={propagation}"));
    }
    if truthy(bind, "/CreateMountpoint") {
        return Err("bind create-mountpoint");
    }
    let volume = get(mount, "/VolumeOptions");
    if truthy(volume, "/NoCopy") {
        parts.push("volume-nocopy".into());
    }
    if !unset(get(volume, "/DriverConfig")) || !unset(get(volume, "/Labels")) {
        return Err("volume driver options");
    }
    let tmpfs = get(mount, "/TmpfsOptions");
    let size = number(tmpfs, "/SizeBytes");
    if size > 0 {
        parts.push(format!("tmpfs-size={size}"));
    }
    let mode = number(tmpfs, "/Mode");
    if mode > 0 {
        parts.push(format!("tmpfs-mode={mode:o}"));
    }
    if parts.iter().any(|part| part.contains(',')) {
        return Err("mount có dấu phẩy trong đường dẫn");
    }
    Ok(parts.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn image() -> Value {
        json!({"Config": {
            "Env": ["PATH=/usr/bin", "NGINX_VERSION=1.27.2"],
            "Cmd": ["nginx", "-g", "daemon off;"],
            "Entrypoint": ["/docker-entrypoint.sh"],
            "ExposedPorts": {"80/tcp": {}},
            "Labels": {"maintainer": "NGINX"},
            "StopSignal": "SIGQUIT",
            "WorkingDir": ""
        }})
    }

    fn container() -> Value {
        json!({
            "Id": "0123456789abcdef".repeat(4),
            "Name": "/web",
            "Image": "sha256:old",
            "Config": {
                "Hostname": "0123456789ab",
                "Image": "nginx:1.27",
                "Env": ["PATH=/usr/bin", "NGINX_VERSION=1.27.2", "APP_MODE=prod", "TOKEN=s3cret"],
                "Cmd": ["nginx", "-g", "daemon off;"],
                "Entrypoint": ["/docker-entrypoint.sh"],
                "ExposedPorts": {"80/tcp": {}, "9000/tcp": {}},
                "Labels": {"maintainer": "NGINX", "team": "web"},
                "StopSignal": "SIGQUIT",
                "Healthcheck": {"Test": ["CMD-SHELL", "curl -f http://localhost/"], "Interval": 10_000_000_000i64, "Retries": 3}
            },
            "HostConfig": {
                "Binds": ["/srv/site:/usr/share/nginx/html:ro"],
                "PortBindings": {"80/tcp": [{"HostIp": "", "HostPort": "8080"}, {"HostIp": "::1", "HostPort": "8081"}]},
                "RestartPolicy": {"Name": "unless-stopped", "MaximumRetryCount": 0},
                "NetworkMode": "frontend",
                "LogConfig": {"Type": "json-file", "Config": {"max-size": "10m"}},
                "Memory": 268435456i64,
                "NanoCpus": 1500000000i64,
                "ShmSize": 67108864i64,
                "CapAdd": ["NET_ADMIN"],
                "ExtraHosts": ["db.local:10.0.0.5"],
                "Tmpfs": {"/run": "size=16m"}
            },
            "Mounts": [
                {"Type": "bind", "Source": "/srv/site", "Destination": "/usr/share/nginx/html", "RW": false},
                {"Type": "volume", "Name": "8f2a1c", "Destination": "/var/cache/nginx", "RW": true}
            ],
            "NetworkSettings": {"Networks": {
                "frontend": {"Aliases": ["web", "0123456789ab", "www"], "IPAMConfig": {"IPv4Address": "172.30.0.10"}},
                "backend": {"Aliases": ["api-proxy"]}
            }}
        })
    }

    #[test]
    fn rebuilds_user_settings_and_skips_image_defaults() {
        let spec = create_spec(&container(), &image()).unwrap();
        let args = spec.create.join(" ");
        assert!(args.starts_with("docker create --name web"));
        assert!(args.contains("--env APP_MODE=prod"));
        assert!(args.contains("--env TOKEN=s3cret"));
        assert!(
            !args.contains("NGINX_VERSION"),
            "image env must follow the new image"
        );
        assert!(!args.contains("--entrypoint"));
        assert!(
            args.ends_with(" nginx:1.27"),
            "command inherited from the image: {args}"
        );
        assert!(args.contains("--label team=web") && !args.contains("maintainer"));
        assert!(args.contains("--expose 9000/tcp") && !args.contains("--expose 80/tcp"));
        assert!(!args.contains("--stop-signal"));
        assert!(args.contains("--health-cmd"));
        assert!(args.contains("--health-interval 10s"));
        assert!(args.contains("--volume /srv/site:/usr/share/nginx/html:ro"));
        assert!(args.contains("--volume 8f2a1c:/var/cache/nginx"));
        assert!(args.contains("--publish 8080:80/tcp"));
        assert!(args.contains("--publish [::1]:8081:80/tcp"));
        assert!(args.contains("--restart unless-stopped"));
        assert!(args.contains("--network frontend --network-alias www"));
        assert!(args.contains("--ip 172.30.0.10"));
        assert!(!args.contains("--network-alias web"));
        assert!(args.contains("--log-driver json-file --log-opt max-size=10m"));
        assert!(args.contains("--memory 268435456") && args.contains("--cpus 1.5"));
        assert!(!args.contains("--shm-size"));
        assert!(args.contains("--cap-add NET_ADMIN"));
        assert!(args.contains("--add-host db.local:10.0.0.5"));
        assert!(args.contains("--tmpfs /run:size=16m"));
        assert!(!args.contains("--hostname"));
        assert_eq!(
            spec.connect,
            vec![
                [
                    "docker",
                    "network",
                    "connect",
                    "--alias",
                    "api-proxy",
                    "backend",
                    "web"
                ]
                .map(str::to_owned)
                .to_vec()
            ]
        );
        assert_eq!(spec.stop_timeout, 10);
    }

    #[test]
    fn entrypoint_override_keeps_the_command() {
        let mut value = container();
        value["Config"]["Entrypoint"] = json!(["/bin/sh", "-c"]);
        value["Config"]["Cmd"] = json!(["echo hi"]);
        let spec = create_spec(&value, &image()).unwrap();
        let tail = &spec.create[spec.create.len() - 3..];
        assert_eq!(tail, ["nginx:1.27", "-c", "echo hi"]);
        assert!(
            spec.create
                .windows(2)
                .any(|w| w[0] == "--entrypoint" && w[1] == "/bin/sh")
        );
    }

    #[test]
    fn unsafe_settings_block_the_update() {
        let mut value = container();
        value["HostConfig"]["AutoRemove"] = json!(true);
        assert!(create_spec(&value, &image()).unwrap_err().contains("--rm"));
        let mut value = container();
        value["HostConfig"]["StorageOpt"] = json!({"size": "10G"});
        assert!(
            create_spec(&value, &image())
                .unwrap_err()
                .contains("storage-opt")
        );
        let mut value = container();
        value["Config"]["Healthcheck"]["Test"] = json!(["CMD", "curl", "-f", "x"]);
        assert!(
            create_spec(&value, &image())
                .unwrap_err()
                .contains("healthcheck")
        );
    }
}
