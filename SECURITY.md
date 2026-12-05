# Security policy

Ferry downloads files from the internet, handles cookies passed on by the browser
extension and keeps passwords for sites with a login. Security reports are welcome
and are handled before any other work.

## Supported versions

Security fixes go into the latest release. Please update before reporting.

| Version | Supported |
| ------- | --------- |
| 0.2.x   | yes       |
| < 0.2   | no        |

## Reporting a vulnerability

Please do **not** open a public issue for a vulnerability.

1. Open the repository's **Security** tab and choose **Report a vulnerability**
   (GitHub private vulnerability reporting), or write to hello@codesxlab.com.
2. Describe the problem, the affected version and, if you can, the steps to
   reproduce it.

You will get an answer within 7 days. Confirmed vulnerabilities are fixed in a
patch release, published with a GitHub security advisory, and you are credited
unless you prefer otherwise.

## In scope

- The app and its download engine (`crates/`)
- The browser extension and its native messaging manifests (`browser/`)
- The release packages: the signed Flatpak repository, the .deb, the AppImage

## What the project does

- Every push, pull request and, once a week, the current code are checked for
  known vulnerabilities in dependencies, for license compatibility and for crate
  sources (`cargo audit`, `cargo deny`; see `deny.toml`).
- The Flatpak repository is signed with GPG; every release lists SHA-256 checksums.
- Passwords are stored in the system keyring, never in a settings file.

## Türkçe

Ferry internetten dosya indirir, tarayıcı eklentisinden gelen çerezleri ve giriş
gerektiren siteler için parolaları işler. Güvenlik bildirimleri memnuniyetle
karşılanır ve diğer işlerden önce ele alınır.

**Desteklenen sürümler:** güvenlik düzeltmeleri en son sürüme gelir (şu an 0.2.x).
Bildirmeden önce lütfen güncelleyin.

**Açık bildirme:** açıkları lütfen herkese açık bir issue olarak **açmayın**.
Deponun **Security** sekmesinden **Report a vulnerability** (GitHub'ın gizli açık
bildirimi) ile ya da hello@codesxlab.com adresine yazarak bildirin. Sorunu,
etkilenen sürümü ve mümkünse yeniden üretme adımlarını yazın. En geç 7 gün içinde
yanıt verilir. Doğrulanan açıklar bir düzeltme sürümüyle kapatılır, GitHub güvenlik
duyurusuyla yayımlanır; isterseniz bildiren olarak adınız anılır.

**Kapsam:** uygulama ve indirme motoru (`crates/`), tarayıcı eklentisi ve native
messaging bildirimleri (`browser/`), yayın paketleri (imzalı Flatpak deposu, .deb,
AppImage).

**Projenin yaptıkları:** her gönderimde, her pull request'te ve haftada bir
bağımlılıklar bilinen açıklar, lisans uyumu ve paket kaynakları açısından denetlenir
(`cargo audit`, `cargo deny`; ayarlar `deny.toml`'da). Flatpak deposu GPG ile
imzalıdır, her sürüm SHA-256 sağlama toplamlarını listeler. Parolalar ayar dosyasında
değil, sistemin anahtar zincirinde tutulur.
