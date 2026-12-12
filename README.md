<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/logo-horizontal-dark.svg">
  <img src="docs/brand/logo-horizontal.svg" width="440" alt="Ferry Download Manager">
</picture>

# Ferry Download Manager

**A fast, native download manager for Linux.**<br>
Splits downloads over several connections, continues them after a pause, a lost connection or a restart,
and takes over downloads from your browser.

[![CI](https://github.com/codesxlab/ferry/actions/workflows/ci.yml/badge.svg)](https://github.com/codesxlab/ferry/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

[Türkçe](#türkçe)

<img src="docs/screenshots/ferry-demo.gif" alt="Ferry downloading the Debian 13.8 netinst ISO over eight connections: the parts bar fills, a finished connection takes over part of another, and the download completes">

<sub>A real download: Debian 13.8 netinst (794.8 MB) from Debian's mirror over 8 connections, limited to 50 MiB/s for the recording. The SHA-256 matched Debian's.</sub>

</div>

## Why Ferry Download Manager

Download managers on Linux are mostly Electron, Java or Flutter apps. Ferry is a GTK 4 / libadwaita app written in
Rust: it looks and behaves like the rest of your GNOME desktop, starts instantly, and its engine is its own (no
aria2 underneath).

- **Faster on most servers.** A file is fetched over up to 32 HTTP connections at once. When a connection finishes
  its part, it takes over half of the slowest remaining part, so all connections stay busy until the end.
- **Follow each download.** The classic layout is the default on Linux and Windows. Each download you add
  individually opens a progress window with speed, time left and a map of the file's parts. Change the number
  of connections, pause or resume there. Closing the window keeps the transfer going. Double-click an unfinished
  download to bring it back. You can turn off automatic opening in the View menu.
- **Two layouts.** The classic layout has a menu bar, a large toolbar, a collapsible category tree and a status
  bar. The modern GNOME layout shows details below the table and folds into a single column on narrow screens.
  Both have sortable columns, file types and queues.
- **Start now or later.** In the classic layout, Download Later adds a paused entry. Select it and choose Resume
  to start. Remove From List keeps finished files. Move to Trash also moves them to the system Trash. Removing
  unfinished downloads cancels them and deletes their partial data.
- **Never starts over by accident.** Progress is saved next to the file (`name.part` + `name.ferry`). After a pause,
  a dropped connection, closing the app or a reboot, the download continues where it stopped. It only starts over
  when the server's file really changed (ETag, Last-Modified or size).
- **Polite with strict servers.** Many mirrors allow two connections per client and answer the rest with
  `429 Too Many Requests`. Ferry lets the extra connections go and reads on with the ones that work, instead of
  hammering the server.
- **Queues and schedules.** Put downloads in queues, each with its own number of downloads at once. A queue can
  start at a set time on the days you choose and stop at another; when it is done, Ferry can quit, suspend or shut
  down the computer (with a minute to cancel).
- **Videos from web pages.** YouTube and many other sites through [yt-dlp](https://github.com/yt-dlp/yt-dlp): pick
  the quality (up to 4K) or sound only (MP3), whole playlists and subtitles. Ferry sets up yt-dlp and Deno (which
  YouTube needs for all of its formats) when you ask, each checked against the SHA-256 its project publishes;
  ffmpeg joins the best video with the best sound.
- **Add many links at once.** Paste any text and Ferry finds the links in it; filter them by type or name, pick
  some and download. A download link you copy is offered too (on Wayland while Ferry's window is in front).
- **Checksums and expired links.** Give a SHA-256 or SHA-512 when adding or later, and Ferry checks the file when it
  is done. When a server refuses an old link, give the download a new one: if it leads to the same file, the
  download continues where it stopped.
- **Watch while it downloads.** "Download in Order" fetches a file from start to end, so Preview can open a video
  in your player before it is complete. A live stream with no end can be stopped and kept.
- **Browser integration.** With the extension for Chrome, Chromium, Brave, Edge, Vivaldi and Firefox, downloads you
  start in the browser open in Ferry, with the cookies and referrer of the page (for downloads behind a login).
  If Ferry is not reachable, the download simply stays in the browser. On a page with a video, **Download Video
  with Ferry** (right-click menu or the extension's button) opens it in Ferry to pick the quality.
- **Settings for the details:** what to do when a file already exists, notifications and a "finished" window,
  retries and timeouts, total and per-download speed limits, the user agent, a proxy (HTTP or SOCKS5) and sites
  with a login. Passwords stay in your system keyring. Each file type gets your own extensions and folder. Site
  rules give one site its own browser identity, extra headers, connections and proxy, and a command of your choice
  can run after each download.
- **Works in the background.** Downloads and scheduled queues go on after the window is closed, with an icon in the
  panel where the desktop has one (KDE Plasma, Cinnamon, Ubuntu). Progress shows on the dock icon, and the computer
  does not go to sleep while downloads run.
- **22 languages:** English, Arabic, Chinese (Simplified), Czech, Dutch, French, German, Hindi, Hungarian,
  Indonesian, Italian, Japanese, Korean, Persian, Polish, Portuguese (Brazil), Romanian, Russian, Spanish, Turkish,
  Ukrainian and Vietnamese, with right-to-left layout for Arabic and Persian.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/main.png" alt="The modern layout: sidebar with download states, queues and file types; a download running over eight connections"><br><sub>Modern layout with queues</sub></td>
    <td width="50%"><img src="docs/screenshots/classic.png" alt="The classic layout: menu bar, large toolbar, category tree and status bar"><br><sub>Classic layout</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/video.png" alt="Adding a video page: quality, whole playlist and subtitles"><br><sub>Videos through yt-dlp</sub></td>
    <td width="50%"><img src="docs/screenshots/links.png" alt="Add Many Links: links found in pasted text, with a filter and check boxes"><br><sub>Many links at once</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/queues.png" alt="A queue that starts at 23:00 and stops at 07:00 every day"><br><sub>Queues with schedules</sub></td>
    <td width="50%"><img src="docs/screenshots/preferences.png" alt="Preferences: keep running without the window, panel icon, keep the computer awake"><br><sub>Preferences</sub></td>
  </tr>
</table>

## Coming from FlareGet?

[FlareGet](https://flareget.com/) was a popular download manager on Linux; its last version came out in April 2020,
and its Pro edition was needed for 16 connections and browser integration. Ferry has the same kind of window (states
and file types on the left, a table, the parts of each download) and is free software with everything included:

| | FlareGet 5.0 | Ferry |
|---|---|---|
| Connections per download | up to 16 (Pro) | up to 32, changeable while running |
| Browser integration | Pro | included (Chromium-based browsers, Firefox) |
| Parts and connections view | yes | yes |
| Proxy, sites with a login | yes | yes, passwords in the system keyring |
| Toolkit, license | Qt, proprietary | GTK 4 / libadwaita, GPL-3.0-or-later |
| Last release | April 2020 | actively developed |

## Measured

Same file, same machine, run back to back. The numbers depend on the server and on your line: if one connection
already fills your bandwidth, more connections cannot make it faster.

| File | Server | 1 connection | Ferry, 8 connections | curl |
|---|---|---|---|---|
| `linux-6.12.tar.xz`, 148 MB | cdn.kernel.org | 1.48 – 1.72 s | **0.44 – 0.47 s** | 2.07 s |
| `ubuntu-24.04.5.1-desktop-amd64.iso`, 6.25 GB | releases.ubuntu.com | – | **about 8 s** | – |

Measured on 2026-12-04 on a datacenter server with a fast uplink (OVH). Every downloaded file was compared with the
publisher's SHA-256 sum. Ferry uses about 55 MB of memory while idle after a 6 GB download (measured with GTK's
Broadway backend) and is a 6 MB binary.

## Install

**Flatpak (recommended).** Ferry's own signed Flatpak repository; updates arrive like any other Flatpak update
(GNOME Software and Discover show them too):

```sh
flatpak install --user https://codesxlab.github.io/ferry/ferry.flatpakref
```

The `.flatpak` file on the [latest release](https://github.com/codesxlab/ferry/releases/latest) installs the same
app offline and also updates from this repository. The repository is signed with the key in
[`build-aux/ferry-repo.asc`](build-aux/ferry-repo.asc) (fingerprint `87B7 7BD4 00BD 8335 7C46  C72A C8A8 2A80 16FD 6918`).

**Ubuntu 24.04, Linux Mint 22, Debian 13 and newer.** Download `ferry_<version>_amd64.deb` from the
[latest release](https://github.com/codesxlab/ferry/releases/latest) and install it:

```sh
sudo apt install ./ferry_*_amd64.deb
```

**AppImage** (the same distributions, and others with glibc ≥ 2.39): download `Ferry-<version>-x86_64.AppImage`,
then

```sh
chmod +x Ferry-*-x86_64.AppImage && ./Ferry-*-x86_64.AppImage
```

The `.deb` and the AppImage do not update themselves; the Flatpak does. `SHA256SUMS` on each release lists the
checksums of every file.

**From source.** You need Rust ≥ 1.95 and the GNOME 50 SDK, or the GTK and libadwaita development files of your
distribution: `cargo build --release -p ferry-gtk` needs GTK ≥ 4.20 and libadwaita ≥ 1.8, and with
`--no-default-features` GTK ≥ 4.14 and libadwaita ≥ 1.5 are enough (see `build-aux/package-linux.sh`). The Flatpak:

```sh
flatpak install --user flathub org.gnome.Sdk//50 org.gnome.Platform//50 \
  org.freedesktop.Sdk.Extension.rust-stable//25.08 org.flatpak.Builder
flatpak run org.flatpak.Builder --user --install --force-clean build-dir build-aux/io.github.codesxlab.Ferry.json
```

## Browser extension

1. Register Ferry with your browsers (native messaging; nothing is sent anywhere). With the Flatpak, run this once
   in a terminal (it is also shown in **Preferences › Browser** with a copy button):

   ```sh
   flatpak run --command=cat io.github.codesxlab.Ferry /app/share/ferry/install-browser-host.sh | sh
   ```

   The sandboxed app cannot write browser settings itself on purpose: a native messaging manifest decides which
   program the browser runs outside the sandbox. The script comes from Ferry's read-only app files. With the `.deb`,
   the AppImage or a build from source, **Preferences › Browser › Set Up** does it directly (after moving the
   AppImage file, run it again).
2. Download `ferry-extension-chromium-<version>.zip` or `ferry-extension-firefox-<version>.zip` from the
   [latest release](https://github.com/codesxlab/ferry/releases/latest) and unzip it.
3. **Chrome, Chromium, Brave, Edge, Vivaldi:** open `chrome://extensions`, turn on **Developer mode**, click
   **Load unpacked** and pick the unzipped folder.
   **Firefox:** open `about:debugging#/runtime/this-firefox` and click **Load Temporary Add-on…** (until the
   extension is signed on addons.mozilla.org, Firefox removes it when it closes).
4. Click the Ferry icon in the toolbar: it should say **Connected to Ferry**.

Browser store listings are planned. Browsers installed as Flatpak or Snap cannot start other programs, so the
extension only works with browsers installed from your distribution or the vendor's package.

## Command line and AI assistants

The running app can be driven from a terminal; `add` starts Ferry when it is not running:

```sh
ferry list                                  # the downloads, numbered
ferry add https://example.com/file.iso --folder ~/ISOs --checksum SHA256
ferry pause 3 · ferry resume 3 · ferry remove 3
```

`ferry mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server on stdin/stdout, so AI assistants
(Claude, Cursor, VS Code…) can list, add, pause, resume and remove downloads. It opens no network port, and removing
never deletes a finished file. Both add into your download folder (or a folder inside it) directly; for any other
folder Ferry shows the add dialog and waits for you to confirm, so no program can drop a file where it would run.
For example in Claude Desktop's `claude_desktop_config.json`:

```json
{ "mcpServers": { "ferry": { "command": "ferry", "args": ["mcp"] } } }
```

With the Flatpak, use `"command": "flatpak", "args": ["run", "io.github.codesxlab.Ferry", "mcp"]`.

## How it works

```
crates/ferry-core   the engine: probe, dynamic segmentation, resume, retries, rate limits, queue (no GTK)
crates/ferry-gtk    the GNOME app; also the native messaging host (`ferry --native-host`)
browser/            the extension (one source, manifests for Chromium and Firefox)
data/, po/          desktop file, AppStream metadata, settings schema, icons, translations
```

- The first request asks for one byte (`Range: bytes=0-0`). A `206` answer proves range support and carries the
  size. Without range support Ferry uses one connection and starts over if it drops.
- Each connection asks for an open-ended range (`bytes=N-`). When it reaches the end of its part and the next part
  is idle and untouched, it just keeps reading the same response: no new request, which matters on servers that
  rate-limit requests.
- Connections are HTTP/1.1 on purpose: HTTP/2 would multiplex them into one TCP connection and lose the speed-up.
- Credentials from the browser (cookies, authorization) are only sent to the origin they belong to; https → http
  redirects are refused; file names are cleaned of path separators and invisible Unicode control characters.
- Videos are fetched by yt-dlp as a separate program. The page's link comes last, after `--`, so it can never pass
  as an option; cookies and a proxy password go to yt-dlp in private files, never on its command line.
- Inside Flatpak, the browser's native messaging manifest points at the launcher Flatpak exports for the app
  (`…/flatpak/exports/bin/io.github.codesxlab.Ferry`), and the sandbox has no write access to the manifest folders. Cookies from the browser go
  to the app in a private file, never on a command line, and are not stored with the download list.

Run the engine tests (no GTK needed): `cargo test -p ferry-core`. They include a local HTTP server that simulates
range support, throttling, dropped connections, connection limits and files that change between sessions.

## Translations

Translations live in [`po/`](po). Most of them were made with machine assistance and have not yet been reviewed by
native speakers: corrections are very welcome as pull requests. To add a language, copy `po/ferry.pot` to
`po/<code>.po`, translate it and add the code to `po/LINGUAS`. The browser extension's strings are in `browser/extension/_locales/`.

## Roadmap

Ferry is in active development. Linux comes first; Windows and macOS are the goal for 2027.
The dates are targets, not promises.

| Version | Target | What |
| ------- | ------ | ---- |
| 0.4 | Q1 2027 | Many sources: mirrors of the same file, FTP and FTPS, whole folders, GitHub releases and Hugging Face models, picking files out of a ZIP on a server, unpacking archives, a command line, aria2 RPC (for AriaNg) and an MCP server |
| 0.5 | Q2 2027 | Torrents (magnet links and .torrent files) and debrid accounts through their official APIs |
| 0.6 | Q3 2027 | Windows preview: 64-bit Windows 10 and 11, signed installer, browser extension |
| 0.7 | Q4 2027 | macOS preview: Apple silicon and Intel, signed and notarized .dmg, browser extension |
| 1.0 | Q1 2028 | First stable version on Linux, Windows and macOS |
| Later | 2028 | Android, iPhone and iPad: the download engine is shared, phones get their own interface |

Windows 7 and 8.1 are not planned: Rust's standard Windows builds need Windows 10 or newer, and
those systems no longer get security updates.

## Security

Dependencies are checked for known vulnerabilities, licenses and sources on every push, every
pull request and once a week (`cargo audit`, `cargo deny`). Please report vulnerabilities
privately as described in [SECURITY.md](SECURITY.md).

## License

Ferry is free software under the [GNU General Public License v3.0 or later](LICENSE).
© 2026 CodesXlab. Ferry is an independent project and not affiliated with any other download manager.

---

## Türkçe

**Ferry Download Manager, Linux için hızlı ve yerel bir indirme yöneticisidir.** Dosyayı aynı anda birden çok bağlantıyla indirir;
duraklatma, kopan bağlantı ya da yeniden başlatmadan sonra kaldığı yerden sürer ve tarayıcıdaki indirmeleri devralır.

<img src="docs/screenshots/dark-narrow.png" width="300" alt="Ferry, koyu tema ve dar pencere">

### Neden Ferry

Linux'taki indirme yöneticilerinin çoğu Electron, Java ya da Flutter uygulaması. Ferry ise Rust ile yazılmış bir
GTK 4 / libadwaita uygulaması: GNOME masaüstünün geri kalanı gibi görünür ve davranır, anında açılır. İndirme motoru
da kendisine ait, altında aria2 yok.

- **Çoğu sunucuda daha hızlı.** Dosya aynı anda en çok 32 HTTP bağlantısıyla çekilir. Kendi parçasını bitiren
  bağlantı, en yavaş kalan parçanın yarısını devralır. Böylece bütün bağlantılar sonuna kadar çalışır.
- **Her indirmeyi ayrı izleyin.** Linux ve Windows'ta varsayılan görünüm klasiktir. Tek tek eklediğiniz
  indirmeler için hız, kalan süre ve dosya parçalarını gösteren bir ilerleme penceresi açılır. Buradan bağlantı
  sayısını değiştirebilir, indirmeyi duraklatabilir ve sürdürebilirsiniz. Pencereyi kapatsanız da indirme sürer.
  Yeniden açmak için bitmemiş indirmeye çift tıklayın. Otomatik açılmayı Görünüm menüsünden kapatabilirsiniz.
- **İki görünüm.** Klasik görünümde menü çubuğu, büyük araç çubuğu, açılır kapanır kategori ağacı ve durum
  çubuğu bulunur. Modern GNOME görünümünde ayrıntılar tablonun altında yer alır ve dar ekranlarda düzen tek sütuna
  iner. İki görünümde de sıralanabilir sütunlar, dosya türleri ve sıralar bulunur.
- **Hemen veya sonra indirin.** Klasik görünümde Sonra İndir, dosyayı listeye duraklatılmış olarak ekler.
  Başlatmak için dosyayı seçip Sürdür'e basın. Listeden Kaldır, biten dosyaları diskte bırakır. Çöpe Taşı,
  dosyaları sistemin çöp kutusuna taşır. Bitmemiş indirmeleri kaldırmak indirmeyi iptal eder ve yarım verileri siler.
- **Yanlışlıkla baştan başlamaz.** İlerleme dosyanın yanında saklanır (`ad.part` + `ad.ferry`). Duraklatma, kopan
  bağlantı, uygulamayı kapatma ya da bilgisayarı yeniden başlatmadan sonra indirme kaldığı yerden sürer. Yalnız
  sunucudaki dosya gerçekten değiştiyse (ETag, Last-Modified ya da boyut) baştan başlar.
- **Katı sunuculara saygılı.** Birçok ayna sunucu istemci başına iki bağlantıya izin verir, fazlasına
  `429 Too Many Requests` döner. Ferry fazla bağlantıları bırakır ve çalışanlarla okumaya devam eder; sunucuyu
  yüklenmez.
- **Sıralar ve zamanlama.** İndirmeleri sıralara koyarsınız; her sıranın aynı anda kaç indirme yapacağı ayrı
  ayarlanır. Bir sıra seçtiğiniz günlerde belirli bir saatte başlayıp başka bir saatte durabilir; bitince Ferry
  kapanabilir, bilgisayarı askıya alabilir ya da kapatabilir (iptal için bir dakika bekler).
- **Web sayfalarındaki videolar.** YouTube ve birçok başka site [yt-dlp](https://github.com/yt-dlp/yt-dlp) ile:
  kaliteyi (4K'ya kadar) ya da yalnız sesi (MP3) seçin, oynatma listelerini ve altyazıları da alın. Ferry, yt-dlp'yi
  ve Deno'yu (YouTube'un tüm biçimleri için gerekli) siz isteyince kurar, ikisini de projelerinin yayımladığı
  SHA-256 ile denetler; ffmpeg en iyi görüntüyü en iyi sesle birleştirir.
- **Çok sayıda bağlantıyı bir kerede ekleme.** Herhangi bir metni yapıştırın, Ferry içindeki bağlantıları bulur;
  türe ya da ada göre süzüp seçtiklerinizi indirin. Kopyaladığınız bir indirme bağlantısı da önerilir (Wayland'de
  Ferry penceresi öndeyken).
- **Sağlama toplamı ve süresi dolan bağlantılar.** Eklerken ya da sonra SHA-256 veya SHA-512 verin, Ferry dosyayı
  bitince denetler. Sunucu eski bağlantıyı reddederse indirmeye yeni bir bağlantı verin: aynı dosyaya gidiyorsa
  indirme kaldığı yerden sürer.
- **İnerken izleyin.** "Sırayla İndir" dosyayı baştan sona indirir; böylece Önizle, video bitmeden onu
  oynatıcınızda açabilir. Sonu olmayan canlı bir yayın durdurulup saklanabilir.
- **Tarayıcı entegrasyonu.** Chrome, Chromium, Brave, Edge, Vivaldi ve Firefox eklentisiyle tarayıcıda başlattığınız
  indirmeler, sayfanın çerezleri ve referansıyla birlikte Ferry'de açılır (oturum isteyen indirmeler için).
  Ferry'ye ulaşılamazsa indirme tarayıcıda kalır. Video olan bir sayfada **Videoyu Ferry ile indir** (sağ tık menüsü
  ya da eklentinin düğmesi) sayfayı Ferry'de açar, kaliteyi siz seçersiniz.
- **Ayrıntılı ayarlar:** dosya zaten varsa ne yapılacağı, bildirimler ve "indirme bitti" penceresi, yeniden
  deneme ve zaman aşımı, toplam ve indirme başına hız sınırı, kullanıcı aracısı, proxy (HTTP ya da SOCKS5) ve giriş
  gerektiren siteler. Parolalar sistem anahtarlığında durur. Her dosya türüne kendi uzantılarınızı ve klasörünüzü
  verebilirsiniz. Site kuralları bir siteye kendi tarayıcı kimliğini, ek başlıklarını, bağlantı sayısını ve
  proxy'sini verir; her indirmeden sonra seçtiğiniz bir komut çalışabilir.
- **Arka planda çalışır.** İndirmeler ve zamanlanmış sıralar pencere kapandıktan sonra da sürer; masaüstünde panel
  varsa (KDE Plasma, Cinnamon, Ubuntu) orada bir simge durur. İlerleme dock simgesinde görünür, indirmeler sürerken
  bilgisayar uykuya geçmez.
- **22 dil:** İngilizce, Almanca, Arapça, Çekçe, Çince (Basitleştirilmiş), Endonezce, Farsça, Felemenkçe, Fransızca,
  Hintçe, İspanyolca, İtalyanca, Japonca, Korece, Lehçe, Macarca, Portekizce (Brezilya), Romence, Rusça, Türkçe,
  Ukraynaca ve Vietnamca; Arapça ve Farsçada sağdan sola düzen.

### Ekran görüntüleri

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/main.png" alt="Modern görünüm: indirme durumları, sıralar ve dosya türleriyle kenar çubuğu; sekiz bağlantıyla süren bir indirme"><br><sub>Sıralarla modern görünüm</sub></td>
    <td width="50%"><img src="docs/screenshots/classic.png" alt="Klasik görünüm: menü çubuğu, büyük araç çubuğu, kategori ağacı ve durum çubuğu"><br><sub>Klasik görünüm</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/video.png" alt="Video sayfası ekleme: kalite, oynatma listesinin tamamı ve altyazı"><br><sub>yt-dlp ile video</sub></td>
    <td width="50%"><img src="docs/screenshots/links.png" alt="Çok Sayıda Bağlantı Ekle: yapıştırılan metindeki bağlantılar, süzgeç ve onay kutuları"><br><sub>Bir kerede çok sayıda bağlantı</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/queues.png" alt="Her gün 23:00'te başlayıp 07:00'de duran bir sıra"><br><sub>Zamanlamalı sıralar</sub></td>
    <td width="50%"><img src="docs/screenshots/preferences.png" alt="Ayarlar: pencere kapanınca çalışmaya devam, panel simgesi, bilgisayarı uyanık tutma"><br><sub>Ayarlar</sub></td>
  </tr>
</table>

### FlareGet'ten mi geliyorsunuz?

[FlareGet](https://flareget.com/) Linux'ta sevilen bir indirme yöneticisiydi; son sürümü Nisan 2020'de çıktı ve
16 bağlantı ile tarayıcı entegrasyonu için Pro sürümü gerekiyordu. Ferry aynı tür pencereye sahiptir (solda durumlar
ve dosya türleri, tablo, her indirmenin parçaları) ve her şeyi içinde olan özgür bir yazılımdır: indirme başına 32
bağlantıya kadar (indirme sürerken değiştirilebilir), ücretsiz tarayıcı entegrasyonu, proxy ve giriş gerektiren
siteler (parolalar sistem anahtarlığında).

### Ölçümler

Aynı dosya, aynı makine, art arda ölçüldü. Sonuç sunucuya ve bağlantınıza göre değişir: tek bağlantı bant
genişliğinizi zaten dolduruyorsa daha çok bağlantı hızlandıramaz.

| Dosya | Sunucu | 1 bağlantı | Ferry, 8 bağlantı | curl |
|---|---|---|---|---|
| `linux-6.12.tar.xz`, 148 MB | cdn.kernel.org | 1,48 – 1,72 sn | **0,44 – 0,47 sn** | 2,07 sn |
| `ubuntu-24.04.5.1-desktop-amd64.iso`, 6,25 GB | releases.ubuntu.com | – | **yaklaşık 8 sn** | – |

4 Aralık 2026'da hızlı bağlantılı bir veri merkezi sunucusunda (OVH) ölçüldü. İndirilen her dosya yayıncının SHA-256
değeriyle karşılaştırıldı. Ferry 6 GB'lık bir indirmeden sonra boştayken yaklaşık 55 MB bellek kullanır (GTK'nın
Broadway arka ucuyla ölçüldü), program dosyası 6 MB'tır.

### Kurulum

**Flatpak (önerilen).** Ferry'nin kendi imzalı Flatpak deposu; güncellemeler diğer Flatpak güncellemeleri gibi
gelir (GNOME Yazılım ve Discover'da da görünür):

```sh
flatpak install --user https://codesxlab.github.io/ferry/ferry.flatpakref
```

[Son sürümdeki](https://github.com/codesxlab/ferry/releases/latest) `.flatpak` dosyası aynı uygulamayı internetsiz
kurar ve o da bu depodan güncellenir. Depo [`build-aux/ferry-repo.asc`](build-aux/ferry-repo.asc) anahtarıyla
imzalıdır (parmak izi `87B7 7BD4 00BD 8335 7C46  C72A C8A8 2A80 16FD 6918`).

**Ubuntu 24.04, Linux Mint 22, Debian 13 ve sonrası.** Son sürümden `ferry_<sürüm>_amd64.deb` dosyasını indirip
kurun:

```sh
sudo apt install ./ferry_*_amd64.deb
```

**AppImage** (aynı dağıtımlar ve glibc ≥ 2.39 olan diğerleri): `Ferry-<sürüm>-x86_64.AppImage` dosyasını indirin,
sonra:

```sh
chmod +x Ferry-*-x86_64.AppImage && ./Ferry-*-x86_64.AppImage
```

`.deb` ve AppImage kendini güncellemez, Flatpak günceller. Her sürümdeki `SHA256SUMS` bütün dosyaların sağlama
toplamlarını listeler. Kaynaktan derleme için yukarıdaki İngilizce bölümdeki komutlar geçerli.

### Tarayıcı eklentisi

1. Ferry'yi tarayıcılarınıza tanıtın (native messaging; hiçbir yere veri gönderilmez). Flatpak sürümünde bir uçbirimde
   şunu bir kez çalıştırın (komut **Tercihler › Tarayıcı** bölümünde kopyalama düğmesiyle de gösterilir):

   ```sh
   flatpak run --command=cat io.github.codesxlab.Ferry /app/share/ferry/install-browser-host.sh | sh
   ```

   Sandbox içindeki uygulamanın tarayıcı ayarlarını kendisinin yazamaması bilinçli bir tercih: yerel mesajlaşma
   manifesti, tarayıcının sandbox dışında hangi programı çalıştıracağını belirler. Betik, Ferry'nin salt okunur uygulama
   dosyalarından gelir. `.deb`, AppImage ya da kaynaktan derlenen Ferry'de **Tercihler › Tarayıcı › Kur** bunu doğrudan
   yapar (AppImage dosyasını taşıdıktan sonra yeniden çalıştırın).
2. [Son sürümden](https://github.com/codesxlab/ferry/releases/latest) `ferry-extension-chromium-<sürüm>.zip` ya da
   `ferry-extension-firefox-<sürüm>.zip` dosyasını indirip açın.
3. **Chrome, Chromium, Brave, Edge, Vivaldi:** `chrome://extensions` sayfasında **Geliştirici modu**nu açın,
   **Paketlenmemiş öğe yükle** ile açtığınız klasörü seçin.
   **Firefox:** `about:debugging#/runtime/this-firefox` sayfasında **Geçici Eklenti Yükle…**'ye tıklayın (eklenti
   addons.mozilla.org'da imzalanana kadar Firefox kapanınca kaldırılır).
4. Araç çubuğundaki Ferry simgesine tıklayın: **Ferry ile bağlı** yazmalı.

Tarayıcı mağazalarında yayın planlanıyor. Flatpak ya da Snap olarak kurulmuş tarayıcılar başka program
başlatamadığı için eklenti yalnız dağıtımın ya da üreticinin paketinden kurulan tarayıcılarla çalışır.

### Komut satırı ve yapay zekâ asistanları

Çalışan uygulama uçbirimden yönetilebilir; `add`, Ferry çalışmıyorsa onu başlatır:

```sh
ferry list                                  # numaralarıyla indirmeler
ferry add https://example.com/file.iso --folder ~/ISOs --checksum SHA256
ferry pause 3 · ferry resume 3 · ferry remove 3
```

`ferry mcp`, standart giriş/çıkış üzerinden çalışan bir [Model Context Protocol](https://modelcontextprotocol.io)
sunucusudur; yapay zekâ asistanları (Claude, Cursor, VS Code…) indirmeleri listeleyebilir, ekleyebilir, duraklatabilir,
sürdürebilir ve kaldırabilir. Ağ portu açmaz; kaldırma işlemi biten bir dosyayı asla silmez. İkisi de indirme
klasörünüze (ya da içindeki bir klasöre) doğrudan ekler; başka bir klasör için Ferry ekleme penceresini açıp onayınızı
bekler, böylece hiçbir program bir dosyayı çalışacağı bir yere bırakamaz. Örneğin Claude Desktop'ın
`claude_desktop_config.json` dosyasında:

```json
{ "mcpServers": { "ferry": { "command": "ferry", "args": ["mcp"] } } }
```

Flatpak sürümünde `"command": "flatpak", "args": ["run", "io.github.codesxlab.Ferry", "mcp"]` kullanın.

### Nasıl çalışır

- İlk istek yalnız bir bayt ister (`Range: bytes=0-0`). `206` yanıtı aralık desteğini kanıtlar ve boyutu verir.
  Aralık desteği yoksa Ferry tek bağlantı kullanır, bağlantı koparsa baştan başlar.
- Her bağlantı açık uçlu bir aralık ister (`bytes=N-`). Kendi parçasının sonuna geldiğinde sonraki parça boşta ve
  hiç başlanmamışsa aynı yanıttan okumaya devam eder: yeni istek açılmaz, bu da istek sınırı koyan sunucularda önemli.
- Bağlantılar bilerek HTTP/1.1: HTTP/2 hepsini tek TCP bağlantısında toplar ve hızlanma kaybolur.
- Tarayıcıdan gelen kimlik bilgileri (çerez, yetki) yalnız ait oldukları kökene gönderilir; https'den http'ye
  yönlendirme reddedilir; dosya adlarından yol ayırıcıları ve görünmez Unicode denetim karakterleri temizlenir.
- Videoları ayrı bir program olarak yt-dlp indirir. Sayfanın bağlantısı en sona, `--` işaretinden sonra konur,
  böylece asla bir seçenek gibi okunamaz; çerezler ve proxy parolası yt-dlp'ye komut satırında değil, özel
  dosyalarla verilir.
- Flatpak içinde tarayıcının yerel mesajlaşma manifesti, Flatpak'ın uygulama için dışa aktardığı başlatıcıyı
  (`…/flatpak/exports/bin/io.github.codesxlab.Ferry`) gösterir; sandbox'ın manifest klasörlerine yazma izni yoktur. Tarayıcıdan gelen
  çerezler uygulamaya özel bir dosyayla iletilir, hiçbir zaman komut satırında görünmez ve indirme listesiyle saklanmaz.

Motor testleri GTK gerektirmez: `cargo test -p ferry-core`.

### Çeviriler

Çeviriler [`po/`](po) klasöründe. Çoğu makine desteğiyle yapıldı ve henüz anadili konuşanlarca gözden geçirilmedi;
düzeltmeler pull request olarak memnuniyetle kabul edilir. Yeni dil eklemek için `po/ferry.pot` dosyasını `po/<kod>.po` olarak kopyalayıp
çevirin ve kodu `po/LINGUAS` dosyasına ekleyin. Eklentinin metinleri `browser/extension/_locales/` altında.

### Yol haritası

Ferry aktif olarak geliştiriliyor. Önce Linux; 2027 hedefi Windows ve macOS. Tarihler hedeftir, söz değildir.

| Sürüm | Hedef | İçerik |
| ----- | ----- | ------ |
| 0.4 | 2027 1. çeyrek | Çok kaynak: aynı dosyanın yansıları, FTP ve FTPS, klasörün tamamı, GitHub sürümleri ve Hugging Face modelleri, sunucudaki bir ZIP'ten dosya seçme, arşiv açma, komut satırı, aria2 RPC (AriaNg için) ve MCP sunucusu |
| 0.5 | 2027 2. çeyrek | Torrent (magnet bağlantıları ve .torrent dosyaları) ve resmî API'leriyle debrid hesapları |
| 0.6 | 2027 3. çeyrek | Windows ön sürümü: 64 bit Windows 10 ve 11, imzalı kurulum, tarayıcı eklentisi |
| 0.7 | 2027 4. çeyrek | macOS ön sürümü: Apple silicon ve Intel, imzalı ve Apple onaylı .dmg, tarayıcı eklentisi |
| 1.0 | 2028 1. çeyrek | Linux, Windows ve macOS'ta ilk kararlı sürüm |
| Sonra | 2028 | Android, iPhone ve iPad: indirme motoru ortak, telefonlara kendi arayüzü |

Windows 7 ve 8.1 planlanmıyor: Rust'ın standart Windows derlemeleri Windows 10 ve üstünü istiyor, bu
sistemler de artık güvenlik güncellemesi almıyor.

### Güvenlik

Bağımlılıklar her gönderimde, her pull request'te ve haftada bir bilinen açıklar, lisans ve kaynak
açısından denetlenir (`cargo audit`, `cargo deny`). Açıkları lütfen [SECURITY.md](SECURITY.md)'de
anlatıldığı gibi gizli olarak bildirin.

### Lisans

Ferry, [GNU Genel Kamu Lisansı v3.0 veya sonrası](LICENSE) altında özgür yazılımdır. © 2026 CodesXlab. Ferry bağımsız
bir projedir, başka bir indirme yöneticisiyle bağlantısı yoktur.
