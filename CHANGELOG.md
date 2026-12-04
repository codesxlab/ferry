# Changelog

## 0.1.2 – 2026-12-05

- AppImage: icons were blurry because the SVG loader of gdk-pixbuf was missing; it is bundled now, and the
  release workflow checks for it. The `.deb` depends on `librsvg2-common` explicitly. Flatpak and `.deb` were
  not affected.

### Türkçe

AppImage'da SVG yükleyicisi eksik olduğu için simgeler bulanıktı; artık pakette ve sürüm iş akışı bunu denetliyor.
`.deb` paketi `librsvg2-common`'a açıkça bağlı. Flatpak ve `.deb` bundan etkilenmemişti.

## 0.1.1 – 2026-12-04

Packaging release; the app works as in 0.1.0.

- Signed Flatpak repository on GitHub Pages: `flatpak install --user https://codesxlab.github.io/ferry/ferry.flatpakref`
  installs Ferry with automatic updates (GNOME Software and Discover show them too). The `.flatpak` bundle of a
  release now points at this repository, so it updates as well.
- `.deb` package and AppImage for Ubuntu 24.04, Linux Mint 22, Debian 13 and newer. Ferry builds against
  libadwaita 1.5 / GTK 4.14 when the `gnome-50` cargo feature is off; the filter in the header bar then uses
  linked toggle buttons instead of `AdwToggleGroup`.
- The browser extension works from the AppImage: the native messaging manifest points at the AppImage file, and
  translations load from inside it.
- Every release download is now built and attached by the release workflow, with `SHA256SUMS`.

### Türkçe

Paketleme sürümü; uygulama 0.1.0 ile aynı çalışır. GitHub Pages'te imzalı Flatpak deposu (otomatik güncellemeyle),
Ubuntu 24.04, Linux Mint 22, Debian 13 ve sonrası için `.deb` paketi ve AppImage eklendi. AppImage'dan tarayıcı
eklentisi de çalışır. Sürüm dosyalarının hepsi artık iş akışıyla üretilip `SHA256SUMS` ile ekleniyor.

## 0.1.0 – 2026-12-04

First release.

- Download engine (`ferry-core`): dynamic segmentation over up to 16 HTTP/1.1 connections, open-ended ranges that
  read on into idle neighbouring parts, resume from `name.part` + `name.ferry` (restarts only when ETag,
  Last-Modified or size changed), retries with backoff, `Retry-After`, graceful handling of servers that limit
  connections (429/503), per-download and global speed limits, queue, safe and unique file names.
- GNOME app: download list with filters, add dialog (link from the clipboard, drag and drop, `ferry <link>`),
  preferences, notifications, the list survives restarts, quit confirmation, narrow-window layout.
- Browser extension for Chromium-based browsers and Firefox via native messaging, with cookies and referrer of the
  page; downloads stay in the browser when Ferry is not reachable.
- 22 languages (English plus 21 translations, right-to-left layout for Arabic and Persian).

### Türkçe

İlk sürüm: birden çok bağlantıyla parçalı indirme ve kaldığı yerden sürdürme yapan motor, GNOME uygulaması (liste,
ekleme penceresi, tercihler, bildirimler), Chromium tabanlı tarayıcılar ve Firefox için eklenti; 22 dilde arayüz
(Arapça ve Farsçada sağdan sola düzen).
