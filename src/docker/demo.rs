//! Representative Docker inventory for `--demo` mode (no daemon required).

use super::{Check, Compose, Container, Inventory};
use crate::state::now;

pub fn demo() -> Inventory {
    let digest = |seed: char| format!("sha256:{}", seed.to_string().repeat(64));
    let compose = |project: &str, service: &str| {
        Some(Compose {
            project: project.into(),
            service: service.into(),
            working_dir: Some(format!("D:/projects/{project}")),
            config_files: vec![format!("D:/projects/{project}/compose.yaml")],
        })
    };
    let item = |name: &str, image: &str, state: &str, version: Option<&str>| Container {
        id: format!(
            "{:0<64}",
            name.bytes().map(|b| format!("{b:x}")).collect::<String>()
        ),
        name: name.into(),
        image: image.into(),
        image_id: format!("sha256:{}", crate::state::hash(name)),
        state: state.into(),
        created: "2026-11-02T08:00:00Z".into(),
        version: version.map(str::to_owned),
        ..Container::default()
    };
    let mut containers = vec![
        Container {
            compose: compose("konexforge-erp", "api"),
            check: Check::Available {
                remote: digest('9'),
            },
            ..item(
                "erp-api-1",
                "ghcr.io/konexforge/erp-api:main",
                "running",
                Some("2.14.0"),
            )
        },
        Container {
            compose: compose("konexforge-erp", "db"),
            check: Check::Current,
            newer_tag: Some("17.2-alpine".into()),
            health: Some("healthy".into()),
            ..item("erp-db-1", "postgres:16.4-alpine", "running", Some("16.4"))
        },
        Container {
            compose: compose("konexforge-erp", "cache"),
            check: Check::Available {
                remote: digest('8'),
            },
            ..item("erp-cache-1", "redis:7-alpine", "running", Some("7.4.1"))
        },
        Container {
            check: Check::Available {
                remote: digest('7'),
            },
            ..item("nginx-proxy", "nginx:1.27", "running", Some("1.27.2"))
        },
        Container {
            check: Check::Downloaded,
            ..item(
                "portainer",
                "portainer/portainer-ce:latest",
                "running",
                Some("2.24.0"),
            )
        },
        Container {
            check: Check::Pinned,
            ..item(
                "mailpit",
                "axllent/mailpit@sha256:4a3ef1e2b7f4c9d0aa11bb22cc33dd44ee55ff66778899aabbccddeeff001122",
                "running",
                None,
            )
        },
        Container {
            check: Check::Local,
            ..item("hrbo-worker", "hrbo-worker:dev", "exited", None)
        },
        Container {
            check: Check::Failed {
                error: "Registry yêu cầu đăng nhập (docker login)".into(),
            },
            ..item(
                "license-audit",
                "registry.konexforge.com/tools/license-audit:1.4",
                "exited",
                None,
            )
        },
        Container {
            check: Check::Available {
                remote: digest('6'),
            },
            blocker: Some("Container dùng --rm (tự xóa khi dừng); hãy tạo lại thủ công.".into()),
            ..item("scratch-runner", "alpine:3.21", "running", None)
        },
    ];
    for container in &mut containers {
        container.digests = vec![digest('1')];
        container.checked_at = Some(now());
    }
    Inventory {
        server_version: "29.1.3 (demo)".into(),
        containers,
    }
}
