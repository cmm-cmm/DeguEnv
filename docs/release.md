# Phát hành: GitHub Releases, npm, website

Tài liệu này mô tả quy trình phát hành DeguEnv: binary trên GitHub Releases, gói npm `deguenv` (và các gói nền tảng `@cmm_cmm/deguenv-*`), và website `deguenv.konexforge.com`. Workflow không lưu bất kỳ npm token nào mà dùng **npm Trusted Publishing (OIDC)**.

## 1. Chuẩn bị phiên bản mới

1. Cập nhật `version` trong `Cargo.toml`, chạy `cargo check` hoặc `cargo build` để cập nhật `Cargo.lock`.
2. Thêm mục `## [X.Y.Z] - YYYY-MM-DD` vào đầu `CHANGELOG.md`.
3. Cập nhật phiên bản trên website (`site/index.html`, `site/vi/index.html`, `site/llms.txt`, `site/llms-full.txt`).
4. Chạy kiểm tra cục bộ:

   ```bash
   cargo fmt --check
   cargo clippy --all-targets --locked -- -D warnings
   cargo test --locked
   cargo +1.89.0 check --all-targets --locked
   node --test npm/deguenv/test/launcher.test.js
   ```

5. Merge nhánh `dev` vào `main`.

## 2. Tự động phát hành khi merge `main`

Workflow **Release** (`.github/workflows/release.yml`) tự động chạy mỗi khi push/merge vào `main`:

- Job `plan` kiểm tra `version` trong `Cargo.toml`, kiểm tra mục tương ứng trong `CHANGELOG.md`, và đối chiếu tag `vX.Y.Z` trên `origin`. Nếu tag đã tồn tại, workflow thoát sạch mà không build/publish lại.
- Nếu là phiên bản mới (`vX.Y.Z` chưa có tag):
  1. Chạy lại toàn bộ **CI** (`.github/workflows/ci.yml`) trên Windows & Linux.
  2. Build binary cho Windows x64 (`x86_64-pc-windows-msvc`), Linux x64 (`x86_64-unknown-linux-gnu` trên Ubuntu 22.04 để tương thích glibc ≥ 2.35), và Linux ARM64 (`aarch64-unknown-linux-gnu`).
  3. Đóng gói npm và kiểm tra lệnh `deguenv --version` sau khi cài tarball trên Windows x64, Linux x64 và Linux ARM64.
  4. Tạo annotated tag `vX.Y.Z` và GitHub Release với `SHA256SUMS` và ghi chú từ `CHANGELOG.md`.
  5. Khi biến repository `NPM_PUBLISH=true`, phát hành các tarball đã kiểm tra bằng npm Trusted Publishing (OIDC). Ba gói nền tảng lên trước, sau đó workflow chờ khoảng 5 phút rồi mới phát hành `deguenv`: máy chủ npm giữ danh sách phiên bản cũ của từng gói tới 5 phút, và `deguenv` hiện ra trước gói nền tảng thì npm sẽ cài thiếu file chạy.

Có thể chạy thử trên bất kỳ nhánh nào bằng **Actions → Release → Run workflow** với `dry_run: true` (mặc định) để kiểm tra build và tải artifact `npm-packages-<version>` mà không gắn tag hay publish.

### Ràng buộc với tính năng tự cập nhật

Các bản DeguEnv đã phát hành tự cập nhật bằng chính những gì workflow này đăng, nên không đổi tên hoặc cấu trúc mà chưa sửa `src/selfupdate.rs`:

- tag `vX.Y.Z` và release được đánh dấu **Latest** (bản prerelease không được báo cho người dùng);
- tên gói `deguenv-vX.Y.Z-<nền tảng>` cùng file `SHA256SUMS`, với file thực thi nằm ở gốc của gói;
- gói npm `deguenv` và cách nó chứa `@cmm_cmm/deguenv-<nền tảng>`.

Ứng dụng cài qua npm hỏi npm registry, các bản khác hỏi GitHub, nên người dùng npm chỉ thấy bản mới sau khi job `npm` chạy xong.

## 3. Cấu trúc gói npm

Gói launcher `deguenv` (`npm/deguenv/`) chỉ chứa `bin/deguenv.js` và khai báo 3 gói binary trong `optionalDependencies`. Mỗi gói nền tảng có trường `os`/`cpu` (và `libc` trên Linux), nên npm chỉ tải đúng binary cho máy người dùng:

| Gói | Rust target | Ghi chú |
| --- | --- | --- |
| `@cmm_cmm/deguenv-linux-x64` | `x86_64-unknown-linux-gnu` | Linux glibc |
| `@cmm_cmm/deguenv-linux-arm64` | `aarch64-unknown-linux-gnu` | Linux glibc |
| `@cmm_cmm/deguenv-win32-x64` | `x86_64-pc-windows-msvc` | Windows ARM64 chạy qua giả lập |

- Phiên bản ổn định (`0.2.0`) publish vào dist-tag `latest`; bản prerelease có `-` (`0.3.0-rc.1`) publish vào dist-tag `next`.
- Biến môi trường `DEGUENV_BINARY` cho phép chỉ định binary `deguenv` khác khi chạy qua launcher.

### Lần publish đầu tiên & thiết lập Trusted Publishing

npm chỉ cho cấu hình Trusted Publisher đối với gói đã tồn tại trên registry:

1. Chạy `Release` workflow với `dry_run: true` và tải artifact `npm-packages-<version>` (bao gồm các file `.tgz` đã được `npm pack` trên Linux để giữ nguyên quyền thực thi `0755` cho binary Linux):

   ```bash
   gh run download <run-id> -n npm-packages-<version> -D npm-artifact
   ```

2. Đăng nhập `npm login`, sau đó publish 3 gói nền tảng trước, `deguenv` sau cùng (dùng trực tiếp các file `.tgz` trong `npm-tarballs/`):

   ```bash
   npm publish ./npm-artifact/npm-tarballs/cmm_cmm-deguenv-linux-x64-<version>.tgz --access public --tag latest
   npm publish ./npm-artifact/npm-tarballs/cmm_cmm-deguenv-linux-arm64-<version>.tgz --access public --tag latest
   npm publish ./npm-artifact/npm-tarballs/cmm_cmm-deguenv-win32-x64-<version>.tgz --access public --tag latest
   npm publish ./npm-artifact/npm-tarballs/deguenv-<version>.tgz --access public --tag latest
   ```

3. Thiết lập Trusted Publisher (GitHub Actions OIDC) cho cả 4 gói:

   ```bash
   for pkg in @cmm_cmm/deguenv-linux-x64 @cmm_cmm/deguenv-linux-arm64 @cmm_cmm/deguenv-win32-x64 deguenv; do
     npm trust github "$pkg" --file release.yml --repo cmm-cmm/DeguEnv --allow-publish -y
   done
   ```

4. Bật biến repository trên GitHub:

   ```bash
   gh variable set NPM_PUBLISH --body true -R cmm-cmm/DeguEnv
   ```

Từ các phiên bản tiếp theo, chỉ cần bump version và merge vào `main` là GitHub Actions tự động publish cả GitHub Release lẫn npm kèm provenance (không cần npm token). Muốn tạm dừng tự động publish npm, xóa hoặc đổi giá trị biến `NPM_PUBLISH`.
