<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/DeguEnv_Brand_Kit/banner/github-readme-banner-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="assets/DeguEnv_Brand_Kit/banner/github-readme-banner-light.png" />
    <img alt="DeguEnv — Universal Development Environment Manager" src="assets/DeguEnv_Brand_Kit/banner/github-readme-banner-dark.png" width="100%" />
  </picture>
</p>

<h1 align="center">DeguEnv</h1>

<p align="center">
  <strong>Universal Development Environment Manager</strong><br />
  <em>One tool. Every runtime. Always up to date.</em>
</p>

<p align="center">
  <a href="https://github.com/cmm-cmm/DeguEnv/actions/workflows/ci.yml"><img src="https://github.com/cmm-cmm/DeguEnv/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-00B4E6.svg" alt="License: MIT" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.89%2B-FF8A3D.svg" alt="Rust 1.89+" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-0B1F3B.svg" alt="Platforms" />
</p>

Ứng dụng Rust hiệu năng cao (ưu tiên Windows) để phát hiện, quản lý, chẩn đoán và cập nhật đồng bộ các runtime cùng công cụ dòng lệnh trên máy. DeguEnv cung cấp **giao diện terminal trực quan (TUI)** đầy đủ icon và chuột/phím tắt, **chế độ CLI** cho tự động hóa và **đầu ra JSON** chuẩn hóa.

DeguEnv là sản phẩm của [KonexForge](https://konexforge.com/).

---

## Tính năng nổi bật

- **Phát hiện nhanh trên máy**: Lập chỉ mục `PATH` một lần (tra cứu O(1)), đọc trực tiếp `npm` global `node_modules` và Cargo `.crates2.json`, truy vấn thẳng npm registry qua HTTP keep-alive (tự fallback về CLI khi có auth/proxy), chạy song song inventory và version probe.
- **Giao diện TUI trực quan & mượt mà**: Hỗ trợ Tiếng Việt / English, theme Tối / Sáng / Đơn sắc (`--color never`), icon rõ ràng cho nguồn cài & trạng thái, spinner tiến độ quét trực tiếp, thẻ chỉ số KPI, xem trước kế hoạch bật/tắt từng mục (`P`), chẩn đoán PATH/quyền ghi (`Y`), lịch sử tương tác (`H`), và điều chỉnh số worker trực tiếp (`+/-`).
- **An toàn & có thể khôi phục**: Khóa tài nguyên liên tiến trình, transaction journal bền vững, tự động ẩn thông tin nhạy cảm (token, mật khẩu, URL credentials), rollback cho `npm`, `pnpm`, `Cargo`, `.NET`, `PHP portable` và `customTools`, cùng cơ chế tự sửa lỗi cập nhật (`--fix`).
- **PHP Portable trên Windows**: Tự ghim runtime từ `PATH`, tải gói ZIP chính thức kiểm tra SHA-256, nạp thử staging với INI/extension hiện hành, chuyển đổi nguyên tử và tự rollback nếu kích hoạt thất bại.

---

## Cài đặt & Chạy thử

Yêu cầu **Rust 1.89+** (trên Windows MSVC cần Visual Studio Build Tools và Windows SDK).

```powershell
# Biên dịch bản release
cargo build --release --locked

# Chạy thử TUI ở chế độ demo (không tác động máy thật)
.\target\release\deguenv.exe --demo --color always

# Quét nhanh công cụ đã cài trên máy
.\target\release\deguenv.exe --check

# Hoặc cài đặt vào PATH của Cargo để gọi `deguenv` ở bất kỳ thư mục nào
cargo install --path . --locked
```

> `deguenv.exe` là binary Rust độc lập (không cần Node.js để chạy). Các adapter như `npm`, `pnpm`, `uv`, `cargo`, `dotnet` sẽ sử dụng executable tương ứng có sẵn trong `PATH`.

---

## Hệ sinh thái hỗ trợ

| Nguồn | Công cụ và runtime |
| --- | --- |
| **Built-in / WinGet / Scoop / Chocolatey** | Claude Code, Codex CLI, GitHub Copilot, Antigravity CLI, Herdr, Git, Lazygit |
| **npm & pnpm** | Toàn bộ gói global (bao gồm `npm` và `pnpm self-update`) |
| **pipx & uv** | Ứng dụng CLI Python đã cài qua `pipx` hoặc `uv tool` |
| **.NET, Cargo & Homebrew** | `.NET` global tools, `Cargo` binaries, `Homebrew` formulae & casks |
| **PHP Portable (Windows)** | Quản lý patch & revision chính thức, xác minh SHA-256, sao lưu & rollback nguyên tử |
| **Custom Tools** | Khai báo executable, lệnh kiểm tra, pin và rollback qua mảng đối số an toàn |

---

## Giao diện TUI

Mở trực tiếp bằng `deguenv`:

- **Thanh điều hướng (`F1–F5` hoặc chuột)**: `☰ Công cụ`, `⚡ Tác vụ`, `◷ Lịch sử`, `⚙ Cài đặt`, `✦ Giới thiệu`.
- **Duyệt & Lọc**:
  - `↑/↓` hoặc `J/K` di chuyển, `Space` đánh dấu, `Ctrl+A` chọn tất cả trong bộ lọc.
  - `/` tìm kiếm tức thì (hỗ trợ `←/→`, `Ctrl+U`, `Ctrl+W`), `V` lọc trạng thái (`Tất cả / Cập nhật / Đang chạy / Cần chú ý / Đã chọn`), `O` sắp xếp (`Nhóm / Trạng thái / Tên A–Z / Nguồn / Ưu tiên`), `g` chuyển nhóm, `Z` chuyển đổi danh mục hỗ trợ.
- **Cập nhật & Bảo trì**:
  - `U` cập nhật mục đang trỏ, `N` cập nhật mục đã chọn, `A` cập nhật tất cả trong nhóm, `P` xem trước & bật/tắt từng mục trong kế hoạch.
  - `B` tiếp tục phiên dở dang, `T` thử lại mục lỗi, `E` sửa lỗi cập nhật, `X` rollback, `Y` chẩn đoán PATH & quyền ghi.
  - `I` / `Enter` mở chi tiết (Tổng quan, Lệnh, Môi trường, Nhật ký tác vụ có phím `R` khôi phục journal, và `PHP Runtime`).
  - `W` mở Worker & Hàng đợi (`Enter` nhảy tới log công cụ, `Space` tạm dừng, `+/-` tăng/giảm số worker trực tiếp 1–16, `C` dừng).
  - `H` xem lịch sử (`Enter` xem chi tiết từng công cụ trong phiên), `D` mở nhật ký trực tiếp, `S` mở Cài đặt (ngôn ngữ, theme, provider, mức nâng, retention log), `?` trợ giúp, `Q` thoát.

---

## Sử dụng CLI & Tự động hóa

```powershell
# Quét phiên bản (văn bản / JSON / làm mới metadata)
deguenv --check
deguenv --check --json
deguenv --check --refresh --all-supported

# Xem kế hoạch & chạy thử
deguenv --plan --json
deguenv --update-all --yes --dry-run

# Thực thi cập nhật
deguenv --yes --no-tui --workers 6
deguenv --group "AI CLI" --same-major --yes
deguenv --update-all --yes

# Lịch sử, chẩn đoán, sửa lỗi, khôi phục & báo cáo
deguenv --history --json
deguenv --transactions --json
deguenv --diagnose git
deguenv --rollback npm:pm2
deguenv --fix all
deguenv --recover all
deguenv --check --report report.json
```

Mã thoát: `0` thành công, `1` có lỗi, `130` bị hủy.

---

## Cấu hình & Dữ liệu

Mặc định dữ liệu và cấu hình lưu tại `%LOCALAPPDATA%\deguenv` (Windows) hoặc `$XDG_DATA_HOME/deguenv` (Linux/macOS), với file cấu hình `deguenv.config.json` (tương thích ngược với `update-manager.config.json` và `update-hub.config.json`).

Xem [deguenv.config.example.json](deguenv.config.example.json) làm mẫu khởi đầu và chạy `deguenv --help` để xem toàn bộ cờ dòng lệnh.

```json
{
  "workers": 4,
  "updateLevel": "minor",
  "logs": {
    "retentionDays": 14,
    "maxTotalMB": 200
  },
  "policies": {
    "npm:typescript": {
      "level": "patch",
      "range": ">=5.8.0 <5.9.0",
      "priority": 8,
      "ignoredVersions": ["5.8.1"]
    }
  }
}
```

### Lập lịch trên Windows

```powershell
deguenv --schedule check --at 09:00 --schedule-preview
deguenv --schedule check --at 09:00
deguenv --schedule update --at 18:00
deguenv --schedule status
deguenv --schedule remove
deguenv --notify-test
```

### PHP Portable trên Windows

```powershell
deguenv --configure-php auto
deguenv --configure-php C:\php\php.exe
deguenv --rollback php --yes
```

---

## Cộng đồng, Nhận diện & Giấy phép

- Bộ nhận diện thương hiệu: [DeguEnv Brand Kit](assets/DeguEnv_Brand_Kit/brand/brand-guide.md)
- Đóng góp mã nguồn: xem [CONTRIBUTING.md](CONTRIBUTING.md)
- Quy tắc ứng xử: xem [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- Báo cáo bảo mật: xem [SECURITY.md](SECURITY.md)
- Lịch sử thay đổi: xem [CHANGELOG.md](CHANGELOG.md)
- Giấy phép: [MIT License](LICENSE)
