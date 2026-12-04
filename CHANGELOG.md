# Changelog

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
