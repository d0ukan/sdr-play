# sdr-play

RTL-SDR ile çalışan, telsiz gibi kullanılan bir masaüstü alıcı. Analog yayınları dinler, dijital telsiz yayınlarını (DMR, P25, NXDN, D-Star, YSF, dPMR, M17) çözer, bandı tarar ve her çağrıyı kayda geçirir.

Tauri 2 (Rust + React/TypeScript) ile yazıldı. Dijital ses çözümü için [dsd-neo](https://github.com/arancormonk/dsd-neo) kullanılır.

## Özellikler

- **Dinleme:** Dijital, FM (dar bant), AM ve geniş bant FM radyo.
- **Dijital protokoller:** DMR, P25 Faz 1/2, NXDN, D-Star, YSF, dPMR, M17. Hangilerinin çözüleceği düğmelerle seçilir. Dijital çağrı yokken analog FM/AM de dinlenebilir.
- **Çağrı bilgisi:** Konuşma grubu (TG), kaynak ID, slot, renk kodu / NAC (`#126 / 294`), şifreli ve acil durum işaretleri, BER ve sağlam kare oranı.
- **Hızlı tarama:**
  - Hazır bantlar, özel aralık ya da kayıtlı kanallar taranır.
  - Eşik ayarlanabilir.
  - Taşıyıcı filtresi ve çözülemeyen kanalları atlama var.
  - Bulunan frekanslar listelenir; istenen frekans kilitlenebilir.
- **Kanal hafızası:** Frekans, mod ve protokoller ad ve grupla kaydedilir. Tek tıkla geri dönülür; ★ ile işaretlenen kanallar taranır.
- **Sinyal tanıma:** Bilinmeyen bir sinyalin fiziksel katman imzası ölçülür: bant genişliği, FSK/PSK, sembol hızı, sapma, TDMA, CTCSS. Buna göre "DMR", "P25 Faz 2", "çağrı cihazı" gibi bir tahmin üretilir.
- **APRS alıcısı:** AFSK 1200 ve AX.25 çözülür; konum, mesaj, nesne, hava durumu, telemetri ve Mic-E paketleri okunur. Konumlar haritada açılabilir.
- **Kalıcı kayıt:**
  - Çağrılar ve APRS paketleri SQLite'a yazılır.
  - Kayıtlar filtrelenebilir, art arda gelen aynı çağrılar tek satırda birleşir.
  - CSV olarak Excel'e aktarılabilir.
- **Ham sinyal (I/Q) kaydı:** İnceleme ve test için.
- **Spektrum ve şelale:** Yakınlaştırma, kaydırma ve otomatik renk aralığı. Log, APRS ve Ayarlar ekranları şelalenin yerinde açılır; spektrum görünür kalır.

## Donanım

- RTL-SDR Blog V4 üzerinde test edildi. Diğer RTL2832U tabanlı alıcılar da büyük olasılıkla çalışır.
- Windows'ta alıcının WinUSB sürücüsüyle kurulu olması gerekir (Zadig ile).

## Kurulum (geliştirme)

Gerekenler:

- Rust (stable)
- Node.js 20+
- Tauri 2 ön koşulları (Windows'ta WebView2 ve MSVC build tools)

Harici araçlar depoya dahil değildir. `tools/` klasörüne şöyle konur:

```
tools/
  rtl-sdr-blog/x64/   rtlsdr.dll, rtlsdr.lib, pthreadVC2.dll, msvcr100.dll  (RTL-SDR Blog sürümü)
  dsd-neo/bin/        dsd-neo.exe ve DLL'leri
```

- dsd-neo başka bir yerdeyse `SDR_PLAY_DSD` ortam değişkeniyle tam yolu verilebilir.
- Linux ve macOS'ta sistemdeki `librtlsdr` kullanılır.

Çalıştırma:

```powershell
npm install
npm run tauri dev
```

Testler:

```powershell
cd src-tauri
cargo test
```

## Dosya konumları

| Ne | Varsayılan | Değiştirmek için |
| --- | --- | --- |
| Çağrı / APRS kaydı | `logs/calls.db` | `SDR_PLAY_LOG_DIR` |
| Ham I/Q kayıtları | `recordings/` | `SDR_PLAY_REC_DIR` |

## Klavye kısayolları

| Kısayol | İşlev |
| --- | --- |
| F5 | Başlat / durdur |
| F6 | Taramayı başlat / durdur |
| F7 | Tutulan kanalı atla |
| Ctrl+S | Frekansı kanal olarak kaydet |
| Ctrl+L | Çağrı kaydı |
| Ctrl+P | APRS |
| Ctrl+, | Ayarlar |
| Ctrl+E | Çağrı kaydını CSV'ye aktar |
| Ctrl+1…4 | Mod: Dijital, FM, AM, Radyo |
| Ctrl+↑ / Ctrl+↓ / Ctrl+0 | Spektrumu yakınlaştır / uzaklaştır / sıfırla |

## Proje yapısı

```
src/                 React arayüzü (bileşenler, IPC, yardımcılar)
src-tauri/src/
  engine.rs          Alıcı döngüsü: SDR → DSP → demodülatör, dekoder, tarayıcı
  dsp/               Filtreler, demodülatörler, FFT
  decoder/           dsd-neo süreci, protokol seçimi, çağrı/kalite olayları
  scanner.rs         Atlama planı ve kanal algılama
  ident.rs           Sinyal tanıma
  aprs/              AFSK demodülatör, AX.25, APRS ayrıştırma
  calllog.rs         SQLite kayıt ve CSV aktarımı
  commands.rs        Arayüze açılan komutlar
  menu.rs            Pencere menüsü
src-tauri/examples/  Komut satırı denemeleri (tarama, I/Q dosyasından sinyal tanıma)
scripts/             Ölçüm ve deneme betikleri
```

## Yasal not

Alıcıyı yalnızca dinlemeye izin verilen yayınlar (amatör telsiz, PMR446, kendi telsiz sistemlerin, yayın radyoları) için kullan. Kamu ve güvenlik telsiz şebekelerinin içeriğini dinlemek, kaydetmek veya şifreli yayınları çözmeye çalışmak yasaktır. Bu uygulama şifre çözmez.
