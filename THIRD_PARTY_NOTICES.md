# Third-party notices

## Stack IEC 61850

FEP ini **tidak lagi memakai libIEC61850**. Seluruh protokol IEC 61850 (MMS/8-1, GOOSE, Sampled
Values, SCL/61850-6) datang dari crate Rust `iec61850-rs` di repo sebelah:

| | |
|---|---|
| Nama | `iec61850-rs` |
| Lokasi | `../iec61850-rs` (path dependency, lihat `Cargo.toml`) |
| Crate yang dipakai | `iec61850-mms`, `iec61850-model`, `iec61850-scl` |
| Lisensi | MIT |
| Bahasa | Rust murni, `#![forbid(unsafe_code)]` |

Akibatnya:

- **Tidak ada folder `native/`**, tidak ada build C, tidak ada `bindgen`, tidak ada `build.rs`,
  dan tidak ada satu pun blok `unsafe` di FEP ini.
- Image produksi & dev tidak lagi memasang `clang`/`libclang-dev`. `cmake` tetap ada, tapi
  hanya karena `rdkafka` membangun librdkafka dari source.
- Build context Docker naik satu tingkat supaya `../iec61850-rs` ikut terbaca
  (lihat komentar di `Dockerfile`).
- **Pertanyaan lisensi GPLv3 tidak berlaku lagi** (docs/CATATAN_TERBUKA.md no. 11): tidak ada
  lagi kode GPLv3 yang di-link ke binary FEP, jadi tidak perlu lisensi komersial MZ Automation
  dan tidak ada kewajiban menyertakan source GPLv3.

### Dua patch libIEC61850 yang dulu dibawa repo ini

Keduanya sudah menjadi perilaku bawaan `iec61850-rs`, jadi tidak ada yang perlu dipatch:

1. **Cancel membawa ctlVal SELECT terakhir, juga kalau SELECT ditolak IED.**
   Dulu butuh `ControlObjectClient_setLastCtlVal()` tambahan karena libIEC61850 hanya
   memperbarui ctlVal setelah select/operate sukses. Sekarang `iec61850::client::Control`
   mencatat nilainya sebelum request dikirim, jadi `Control::last_ctl_val()` benar apa pun
   jawaban IED.

2. **LastApplError dengan `error`/`ctlNum`/`addCause` bertipe INTEGER maupun UNSIGNED.**
   Dulu libIEC61850 membuang LastApplError yang memakai tipe lain diam-diam. Decoder
   `iec61850-mms` menerima keduanya, dan ada test yang menjaganya
   (`report::included_tests::last_appl_error_accepts_integer_and_unsigned_fields`).

## Simulator IED untuk pengujian

`docker/Dockerfile.dev` dulu membangun `server_example_basic_io` dan `mms_utility` dari source
libIEC61850. Penggantinya:

| Dulu | Sekarang |
|---|---|
| `ied-sim` (`server_example_basic_io`) | `ied_simulator` dari `iec61850-rs` (MMS + reporting + kontrol + GOOSE) |
| `mms_utility` | `tools/iec61850-cli` milik repo ini: `browse` dan `poll` |

## Dependency Rust lain

Dependency crates.io (tokio, rdkafka, tokio-postgres, serde, chrono, dan seterusnya) tercantum di
`Cargo.toml` beserta versinya; lisensinya MIT/Apache-2.0 kecuali disebut lain oleh crate-nya
sendiri. `rdkafka` membangun librdkafka (BSD-2-Clause) dari source saat build.
