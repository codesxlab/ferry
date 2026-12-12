# Changelog

## Unreleased (0.4)

- **Ferry on Windows** (preview): the same app with a Setup program and a portable ZIP for 64-bit Windows 10 and 11.
  One window only (a second start hands its links to the first), the browser extension connected by the installer,
  an icon in the notification area with Windows notifications, passwords in the Windows Credential Manager, suspend
  or shut down after a queue, and videos with yt-dlp, Deno and ffmpeg, which Ferry sets up when you ask. It opens
  in the classic layout, in a window with the system's own title bar.
- **Classic layout:** collapse file types, unfinished downloads and queues in the category tree. The toolbar
  groups related actions. The table shows progress percentages beside the bars and keeps its headers and grid
  lines when empty. Linux and Windows now use this layout by default.
- **Progress windows** show speed, time left, parts and connections for each download in the classic layout.
  Double-click an unfinished download to reopen its window. The View menu controls automatic opening for new
  single downloads.
- **Classic dialogs** let you set a file name, start now or add a paused download, and open the file or
  its folder when it finishes. Before cancelling, removing or clearing downloads, you can review the files.
  Moving finished files to the Trash requires confirmation. If the move fails, the entry stays in the list.
- **Mirrors:** more links to the same file; each is checked (size, byte ranges, sample bytes) before it gets parts of
  the download, and one that sends other bytes is dropped.
- **FTP and FTPS** downloads, in parts where the server allows it.
- **Whole folders:** a link to an FTP folder or a web server's folder page lists its files and subfolders; pick what
  to download and the folder structure is kept.
- **GitHub releases and Hugging Face models and datasets:** their files are listed through the official APIs and
  checked against the SHA-256 each publishes.
- **Look inside a ZIP on a server** without downloading it, and unpack only the files you choose.
- **Command line** (`ferry list`, `ferry add`, `ferry pause|resume|remove`) and an **MCP server** (`ferry mcp`) for
  AI assistants; both use the running app and add into other folders than the download folder only after you
  confirm.
- **Export and import settings**, without passwords.

### Türkçe

- **Windows'ta Ferry** (önizleme): 64 bit Windows 10 ve 11 için kurulum programı ve taşınabilir ZIP ile aynı
  uygulama. Tek pencere (ikinci açılış bağlantılarını ilkine verir), kurulumla bağlanan tarayıcı eklentisi, bildirim
  alanında simge ve Windows bildirimleri, şifreler Windows Kimlik Bilgileri Yöneticisi'nde, kuyruk bitince uyutma ya
  da kapatma, istenince kurulan yt-dlp, Deno ve ffmpeg ile videolar. Klasik görünümle ve Windows'un kendi başlık
  çubuğuyla açılır.
- **Klasik görünüm:** kategori ağacında dosya türlerini, bitmemiş indirmeleri ve sıraları açıp kapatabilirsiniz.
  Araç çubuğunda ilgili işlemler bir arada. Listede ilerleme çubuklarının yanında yüzde değerleri görünüyor.
  Liste boşken de sütun başlıkları ve satır çizgileri kalıyor. Linux ve Windows'ta varsayılan görünüm artık klasik.
- **İlerleme pencereleri** klasik görünümde her indirme için hızı, kalan süreyi, parçaları ve bağlantıları gösterir.
  Yeniden açmak için bitmemiş indirmeye çift tıklayın. Tek tek eklenen indirmelerde pencerenin otomatik açılmasını
  Görünüm menüsünden ayarlayabilirsiniz.
- **Klasik pencerelerde** dosyaya ad verebilir, hemen indirebilir veya duraklatılmış olarak ekleyebilirsiniz.
  İndirme bitince dosyayı veya klasörünü açabilirsiniz. İptal etmeden, listeden kaldırmadan veya listeyi
  temizlemeden önce ilgili dosyaları görebilirsiniz. Biten dosyaları çöpe taşımak için onay gerekir. Taşıma
  başarısız olursa kayıt listede kalır.
- **Yansılar:** aynı dosyanın başka bağlantıları; her biri parça almadan önce denetlenir (boyut, bayt aralıkları,
  örnek baytlar), farklı bayt gönderen bırakılır.
- **FTP ve FTPS** indirme, sunucu izin veriyorsa parçalı.
- **Bütün klasörler:** bir FTP klasörünün ya da web sunucusu klasör sayfasının bağlantısı dosyalarını ve alt
  klasörlerini listeler; seçtikleriniz klasör yapısı korunarak iner.
- **GitHub sürümleri ve Hugging Face modelleri/veri setleri:** dosyaları resmî API'lerle listelenir ve her birinin
  yayımlanan SHA-256 değeriyle denetlenir.
- **Sunucudaki ZIP'in içine bakma:** tamamını indirmeden yalnız seçtiğiniz dosyaları açın.
- **Komut satırı** (`ferry list`, `ferry add`, `ferry pause|resume|remove`) ve yapay zekâ asistanları için **MCP
  sunucusu** (`ferry mcp`); ikisi de çalışan uygulamayı kullanır, indirme klasörü dışındaki klasörlere yalnız
  onayınızla ekler.
- **Ayarları dışa ve içe aktarma**, şifreler hariç.

## 0.3.1 – 2026-12-06

- **Live streams survive a broken connection:** when the connection to internet radio or another live sound or video
  stream breaks, Ferry connects again and records on after what it has, instead of starting the file over. When the
  stream cannot be reached again, what was recorded is kept as the finished file and Ferry says so.
- **Progress in Cinnamon's window list** (Linux Mint) and other desktops that read XApp window hints, next to the
  dock progress Ubuntu Dock, Dash to Dock and Plasma already showed.

### Türkçe

- **Canlı yayınlar bağlantı kopmasına dayanıyor:** internet radyosu ya da başka bir canlı ses/video yayınının
  bağlantısı koparsa Ferry yeniden bağlanır ve kaydı baştan başlatmak yerine sonuna eklemeye devam eder. Yayına bir
  daha ulaşılamazsa o ana kadar kaydedilen bitmiş dosya olarak saklanır ve Ferry bunu bildirir.
- **Cinnamon'un pencere listesinde ilerleme** (Linux Mint) ve XApp pencere ipuçlarını okuyan diğer masaüstlerinde;
  Ubuntu Dock, Dash to Dock ve Plasma'daki dock ilerlemesinin yanında.

## 0.3.0 – 2026-12-06

Queues, videos and many links at once.

- **Queues and schedules:** put downloads in queues, each with its own number of downloads at once and order; a
  queue can start and stop at set times on the days you choose; when it is done, Ferry can quit, suspend or shut
  down the computer (with a minute to cancel). The computer does not go to sleep while downloads run.
- **Videos** from YouTube and many other sites through yt-dlp: quality up to 4K or sound only (MP3), playlists and
  subtitles. Ferry sets up yt-dlp and Deno when you ask, each checked against the SHA-256 its project publishes,
  and keeps them up to date; ffmpeg joins video and sound. The browser extension gets "Download Video with Ferry".
- **Add many links at once:** paste any text, filter the links Ferry finds by type or name, pick and download. A
  download link you copy is offered too.
- **Checksums:** give a SHA-256 or SHA-512 when adding or later; Ferry checks the file when it is done, or checks a
  finished file now.
- **New link** for a download whose link expired: when it leads to the same file, the download continues.
- **Site rules:** user agent, extra headers, connections and proxy for single sites.
- **Healthier connections:** a connection far slower than the others, or silent, is replaced; the connection limit a
  server showed is remembered for all downloads from it.
- **Download in order** and **Preview**: open a video in your player before it is complete. A live stream with no
  end can be stopped and kept.
- **Classic layout** with a menu bar, a large toolbar, a category tree, a status bar and a tabbed options window,
  next to the modern GNOME layout.
- Works in the background with an icon in the panel (where the desktop shows one), progress on the dock, and a
  command of your choice after each download.
- The language of the interface can be chosen in the preferences.
- Translations of all new text in the 21 languages (machine-assisted, corrections welcome).

### Türkçe

Sıralar, videolar ve bir kerede çok sayıda bağlantı: kendi eşzamanlı sayısı, sırası ve zamanlaması olan sıralar
(bitince çıkma, uyku ya da kapatma); yt-dlp ile YouTube ve başka sitelerden video (4K'ya kadar kalite, yalnız ses,
oynatma listesi, altyazı; yt-dlp ve Deno onayınla kurulur, SHA-256 ile denetlenir); yapıştırılan metindeki
bağlantıları süzüp indirme; SHA-256/SHA-512 denetimi; süresi dolan indirmeye yeni bağlantı; site kuralları; yavaş
bağlantıların yenilenmesi; sırayla indirip bitmeden izleme, sonsuz yayını durdurup saklama; klasik görünüm
(menü çubuğu, büyük araç çubuğu, kategori ağacı, sekmeli seçenekler penceresi); arka planda çalışma ve panel
simgesi, dock'ta ilerleme, indirme sonrası komut; arayüz dili seçimi. Yeni metinler 21 dilde.

## 0.2.0 – 2026-12-05

A classic download manager window and many more settings.

- **Main window:** sidebar with download states (all, downloading, queued, paused, finished, failed, cancelled)
  and file types, each with a count; a table with sortable, resizable columns you can show or hide (name, size,
  status, progress, speed, time left, connections, added); a toolbar and a right-click menu for the selection;
  folds into one column on narrow windows.
- **Details pane:** a bar of the file's parts and a table of its connections (range, progress, speed, server); the
  number of connections can be changed while the download runs; an info tab with address, location, server and
  times.
- **Preferences** on six pages: what to do when a file exists (new name, replace when complete, skip),
  notifications for finished and failed downloads, an optional "finished" window, quit when all are done; your own
  extensions and folder per file type; retries, timeouts, total and per-download speed limits, user agent; proxy
  (environment, manual HTTP or SOCKS5 with login) and sites with a login (HTTPS only), with passwords in the system
  keyring; light or dark style, total speed in the window title.
- Cancelled downloads stay in the list and can be restarted; restart and remove work on several downloads at once.
- Up to 32 connections per download. New icon.
- Engine: live connection changes respect servers that limit connections; downloads never share a partial file,
  also when overwriting; links are parsed once, with the engine's own URL parser.
- Translations of all new text in the 21 languages (machine-assisted, corrections welcome).

### Türkçe

Klasik indirme yöneticisi penceresi ve çok daha fazla ayar: solda durum ve dosya türü kategorileri, sıralanabilir
sütunlu tablo, araç çubuğu ve sağ tık menüsü; seçili indirmenin parça şeridi ve bağlantı tablosu, indirme sürerken
değiştirilebilen bağlantı sayısı; altı sayfalık ayarlar (dosya varsa ne yapılacağı, bildirimler, yeniden deneme ve
zaman aşımı, hız sınırları, kullanıcı aracısı, proxy ve giriş gerektiren siteler, dosya türü başına uzantı ve
klasör, görünüm). İndirme başına 32 bağlantı, yeni simge, 21 dilde çeviri.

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
