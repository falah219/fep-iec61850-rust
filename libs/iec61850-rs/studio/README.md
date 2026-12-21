# IEC 61850 Studio

Aplikasi desktop untuk **menguji IED / RTU IEC 61850 yang sudah ada** dan
**mensimulasikan IED** dari file SCL. Dibangun di atas crate `iec61850-*`
(pure Rust) dengan UI [Tauri 2](https://tauri.app) (HTML/JS tanpa npm).

## Fitur

| Menu | Kegunaan |
|---|---|
| **Koneksi** | Hubungkan ke IED/RTU via MMS (port 102), *Full OSI stack* (Session+Presentation+ACSE) atau compact, TLS/mTLS (IEC 62351-4). Profil koneksi tersimpan, impor IP dari file SCD. Beberapa koneksi sekaligus. |
| **Browser Model** | Discovery LD → LN → FC → DO → DA (GetNameList dengan paging), daftar DataSet & isinya, baca nilai dengan nama & tipe tiap komponen (GetVariableAccessAttributes), dekode quality / Dbpos / ctlModel, MMS Write dengan tipe otomatis, *watch list* dengan polling. |
| **Report** | Daftar BRCB/URCB, baca semua atribut RCB (TrgOps, OptFlds, IntgPd, …), Enable/Disable, GI, ubah konfigurasi; aliran report real-time dengan nama member dataset, alasan (dchg/qchg/integrity/GI), EntryID; ekspor CSV. |
| **Kontrol** | Direct operate, SBO normal, SBOw enhanced, select-only, cancel; orCat/orIdent/ctlNum, flag Test, interlock-/synchro-check. AddCause dibaca dari **LastApplError** (penomoran IEC 61850-7-2). Status stVal/q/t & riwayat perintah. |
| **HMI / SLD** | *Single line diagram* real-time: busbar per level tegangan, PMT/PMS/PMS tanah, CT/VT, trafo, saluran/kabel. Warna status, transisi & bad-state berkedip, tanda kualitas invalid/test. Kotak pengukuran P/Q/I/V/f (MMXU). Klik switch → kontrol **Select → Eksekusi / Batal** (SBO) atau konfirmasi (direct). Diagram dibuat dari bagian `<Substation>` SCL (SSD/SCD), otomatis dari model IED (XCBR/XSWI/CSWI/TCTR/TVTR/MMXU), atau JSON. |
| **GOOSE** | *Sniffer*: semua stream GOOSE (GoCBRef, APPID, MAC, VLAN, stNum/sqNum, TAL, confRev, test, ndsCom, nilai dataset), deteksi gap sqNum & **timeout TAL**. *Publisher*: kirim GOOSE uji ke IED subscriber dan picu perubahan state (stNum+1). |
| **Simulator IED** | Muat ICD/CID/SCD → IED virtual lengkap (model dari DataTypeTemplates, nilai DAI/enum, dataset, RCB, objek kontrol sesuai ctlModel, GOOSE). Ubah nilai proses (status, pengukuran, quality), drift analog, tolak semua kontrol (uji penanganan error di master). CSWI mengikuti ke XCBR/XSWI. |
| **Skenario Test** | Susun langkah uji (read & bandingkan, write, kontrol + AddCause yang diharapkan, enable report, GI, tunggu report, delay), ulangi N kali, laporan **HTML/JSON**. |
| **Log** | Semua transaksi (TX/RX), report, kontrol, GOOSE dan simulator; filter & ekspor CSV. |

## Susunan

```
studio/
├── studio-core/     logika backend (crate library, 56 unit test, tanpa GUI)
│   ├── src/client.rs       asosiasi MMS: connect, discover, read/write, report, control
│   ├── src/simulator.rs    simulator IED dari SCL
│   ├── src/goose_mon.rs    monitor & publisher GOOSE
│   ├── src/sld.rs          single line diagram
│   ├── src/testrunner.rs   skenario test otomatis
│   ├── src/values.rs       dekode & format nilai MMS
│   ├── src/host.rs         network interface, profil koneksi, file
│   └── src/state.rs        state aplikasi, log, trait EventSink & FileDialogs
├── src-tauri/       shell Tauri (hanya window + 43 command tipis)
└── dist/            UI (HTML/CSS/JS, tanpa build step)
```

Seluruh perilaku ada di `studio-core`, yang diuji tanpa membuka window:
`cargo test -p iec61850-studio-core`. `src-tauri` hanya memetakan command dan
dialog, sehingga bug logika tertangkap oleh test, bukan oleh klik manual.

## Menjalankan

Butuh Rust 1.82+ dan Tauri CLI:

```sh
cargo install tauri-cli --version "^2"
```

Dependensi sistem: macOS butuh Xcode Command Line Tools; Linux butuh
`libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev`;
Windows butuh WebView2 runtime (sudah ada di Windows 11).

```sh
cd studio/src-tauri
cargo tauri dev      # mode pengembangan
cargo tauri build    # bundel: .app/.dmg (macOS), .deb (Linux), .msi (Windows)
```

Ikon aplikasi untuk semua format platform dibuat sekali dari `icons/icon.png`:

```sh
cargo tauri icon icons/icon.png
```

Test backend (tanpa GUI, tidak butuh library webview):

```sh
cargo test -p iec61850-studio-core
```

## Alur cepat

1. **Simulator IED** → *Gunakan contoh bawaan* → port `10102` → *Start simulator* → *Hubungkan klien*.
2. **Browser Model** terbuka otomatis setelah discovery; klik `XCBR1 › ST › Pos` untuk membaca nilai.
3. **Report** → pilih `brcbStatus` → *Enable* → *GI*.
4. **Kontrol** → `CSWI1.Pos` → *CLOSE* (SBOw) — report data-change dan GOOSE terkirim.
5. **Skenario Test** → *Jalankan* → *Ekspor laporan HTML*.
6. **HMI / SLD** → *Coba cepat: simulator GI + HMI* — menjalankan simulator gardu
   induk 150/20 kV (6 bay, `studio-core/assets/substation_gi.scd`) dan menampilkan
   diagramnya.

Untuk perangkat nyata: menu **Koneksi**, isi IP, pilih *Full OSI*, *Hubungkan*.

## Catatan jaringan GOOSE

- **raw** = Ethernet asli (EtherType 0x88B8). Linux: butuh root / `CAP_NET_RAW`.
  macOS: butuh akses `/dev/bpf*` — jalankan sebagai root atau pasang *ChmodBPF*
  (ikut installer Wireshark). Windows: belum didukung (gunakan Linux/macOS untuk
  GOOSE nyata).
- **udp** = multicast UDP (default `239.192.0.1:8102`) untuk menghubungkan
  simulator antar-proses/host tanpa hak akses khusus. Ini bukan encapsulation
  IEC 61850-8-1; hanya untuk simulasi.

## Perbedaan dari versi Go/Wails

- **TLS tanpa verifikasi sertifikat tidak lagi didukung.** rustls tidak
  menyediakan mode "terima sertifikat apa pun"; isi file CA (PEM). Centang
  *skip verify* akan ditolak dengan pesan, bukan diam-diam menurunkan keamanan.
- **Dialog file**: satu implementasi lintas platform lewat `tauri-plugin-dialog`,
  menggantikan panel Objective-C buatan sendiri di macOS (`dialog_darwin.go`)
  plus jalur Wails untuk platform lain.
- UI (`dist/app.js`, `dist/hmi.js`, `dist/style.css`) tidak berubah; satu file
  baru `dist/tauri-bridge.js` memetakan `window.go.main.App.*` dan
  `window.runtime.EventsOn` ke IPC Tauri.

## Keamanan

Perintah kontrol ke perangkat nyata dapat menggerakkan peralatan primer. Gunakan
flag *Test*, bay dalam mode uji/lokal, dan izin kerja yang berlaku sebelum
menguji kontrol pada sistem bertegangan.
