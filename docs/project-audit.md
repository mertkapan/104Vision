# 104Vision klasör analizi

Son inceleme: 9 Aralık 2026. Bu belge çalışma klasörünün ürün ve teknik durumunu özetler; derleme çıktıları ve bağımlılık önbellekleri kaynak envanterine dahil edilmemiştir.

## Klasör yapısı

| Yol | İçerik | Durum |
| --- | --- | --- |
| `apps/desktop` | Tauri v2 kabuğu, React/TypeScript arayüzü ve Rust komut katmanı | Çalışan prototip |
| `apps/cli` | Yerel görsel ve video işleme, video probe ve FFmpeg/FFprobe durum CLI'si | Görsel PNG ve video MKV çıktısı; CPU/GPU seçimi; video iptali ve ilerleme raporu |
| `crates/vision-core` | Görüntü tipleri, geometri, pipeline ve hata modeli | Kullanımda |
| `crates/vision-sr` | Bicubic, Lanczos3 ve EdgeAdaptive uzamsal ölçekleme | CPU referansı |
| `crates/vision-gpu` | `wgpu`/WGSL compute SR+DR yolu ve adaptör keşfi | Gerçek GPU yolu; SR ve DR pipeline'ları bağlamda tutulur; makinede Vulkan/NVIDIA RTX 2050 gözlenmiş |
| `crates/vision-nr`, `vision-dr`, `vision-adaptive` | Gürültü azaltma, detay düzenleme, içerik analizi/profili | Geleneksel görüntü işleme ve heuristikler; öğrenilmiş model değil |
| `crates/vision-media` | FFprobe/FFmpeg video analizi, kare örnekleme ve akış işleme | Kaynak kare PTS'leri MKV zaman tabanı çözünürlüğünde korunuyor; hostta ölçülen hata ≤0,5 ms; PTS ön taraması 500.000 kare / 32 MiB ile sınırlı |
| `crates/vision-engine` | Masaüstü ve CLI tarafından paylaşılan NR→SR→DR kare orkestrasyonu | Kullanımda; GPU ve CPU yolu |
| `crates/vision-fg` | Deneysel CPU blok-hareket ara kare tahmini ve sahne-kesmesi geri dönüşü | Masaüstünde isteğe bağlı 2× CFR modu; gerçek klip kalitesi ölçülmedi |
| `benchmarks/sr-quality` | Referans görüntü üzerinden CPU ve wgpu SR metrik aracı | Çalışır; üç fotoğraf ve üç anime çiziminden oluşan küçük lisanslı küme ölçüldü; doğal düşük çözünürlüklü referans ve video kıyası yok |
| `ANR-FG-V.B20` (yalnızca yerel inceleme kopyası) | Oyun render girdilerini kaydetme ve replay/test altyapısı | Normal video interpolasyonu API'si değil; public source checkout'a dahil edilmez |
| `docs` | Mimari kararlar, teknoloji/lisans araştırması ve bu analiz | Geliştirici dokümantasyonu |

## Tasarım ve marka

`gui.png`, sol navigasyonlu, koyu temalı, iki sütunlu bir medya işleme ekranı tarif ediyor. Uygulama bu temel yerleşimi koruyor. Kaynak `logo.png` beyaz zeminli ve değiştirilmedi; koyu arayüz için ayrı şeffaf amblem PNG'si ve arayüzde yazılan marka adı kullanılıyor. `gui.png`, `logo.png` ve `ANR-FG-V.B20/` yerel inceleme girdileridir; GitHub kaynak kopyasına eklenmez. Tasarım görselindeki 4K/AI, kare üretimi ve URL girdisi gibi ifadeler uygulanmış özellik sayılmıyor.

## ANR paketinin kapsamı ve sınırı

Yerel `README.md`, ANR FG/SR/RR ürünlerinin kapalı beta olduğunu, ana kaynak kodunun yayımlanmadığını ve `nr-record` aracının oyunların FG/SR girdilerini kaydedip üçüncü taraf sağlayıcılara replay yaptığını açıklıyor. Paket içinde bu kayıt/replay yardımcılarının kaynak kodu, test klipleri ve Bazel yapılandırması mevcut. Akış; D3D12/Vulkan oyun entegrasyonu, NGX/OptiScaler kancaları, oyun tarafından sağlanan renk/derinlik/hareket girdilerine dayanıyor. Bu nedenle FFmpeg'den çözülen sıradan video kareleri için drop-in interpolasyon motoru değil. Yerel kopyada kök lisans ve dağıtılabilir ANR runtime'ı da yok. Yetkili API, lisans ve yeniden dağıtım izni ayrıca sağlanmadıkça paketi değiştirmek, çalıştırılabilir bileşenlerini derlemek veya ürüne dağıtmak uygun değil.

## Şu an gerçekten çalışanlar

- Yerel görsel seçimi, sınırlı boyut doğrulaması, CPU/GPU uzamsal büyütme, adaptif NR→SR→DR sıralaması, önce/sonra görünümü ve PNG dışa aktarma.
- Bu oturumda tamamlanan görsel ve video işlemleri geçmişte listelenir. Video işi yeniden açılınca kaynak/çıktı karşılaştırması, oynatma ve MKV kaydetme eylemi geri yüklenir; geçmiş kalıcı değildir ve uygulama oturumuyla sınırlıdır.
- Video metadata/kare önizleme ve FFmpeg ile kareleri belleğe topluca yüklemeden işleme; FFprobe analizi, ilk kare önizlemesi, profil örnekleri ve işlem boyunca alt süreci durduran iptal, ölçülen kare işleme FPS'i ve MKV dışa aktarma. İşlem hazırlık, zaman damgası tarama ve kare işleme aşamalarını gösterir. FFprobe metadata JSON çıktısı 16 MiB, PTS çıktısı 32 MiB/500.000 kare, ham kare önizlemesi 20 MP / 80 MB ile sınırlıdır.
- Video için eşit aralıklı beş başlangıç örneği analiz edilir. İşleme sırasında yaklaşık saniyede bir içerik/gürültü örneği alınır; içerik sınıfı veya anlamlı gürültü profili değişikliği üç ardışık örnekle doğrulanır. Sayısal kontroller yaklaşık yarım saniyelik kare geçişinde harmanlanır; çıktı boyutu sabit kalır. Sınıf geçişleri ve gürültü profili güncellemeleri raporlanır.
- Masaüstü ve CLI aynı profil izleyicisini kullanır. 10 saniyelik yapay `testsrc2` klibinde 7. saniyeden sonra gürültü eklendi; CPU CLI işlemi 100 kareyi 1920×1080, 10 FPS MKV'ye aktardı ve JSON'da `profile_adjustments=1`, `profile_transitions=0` raporladı. Bu kontrol profil güncelleme hattını doğrular; görüntü kalitesi doğrulaması değildir.
- Bir lisanslı şehir time-lapse kaynağının ilk beş saniyesi 640×360'a düşürülüp CLI CPU hattından 1080p'ye işlendi. 150 kare/30 FPS çıktıda PSNR 29.1113 dB ve FFmpeg SSIM All 0.845227 ölçüldü; bicubic FFmpeg baseline sırasıyla 29.0892 dB ve 0.837620 verdi. Fark küçüktür ve tek klipten genel kalite sonucu çıkarılamaz; metodoloji/atıf `benchmarks/reference-video/README.md` içinde.
- İkinci örnek olarak CC BY 3.0 Big Buck Bunny kuş animasyonu kullanıldı. 640×360 girdiden CLI CPU 1920×1080/24 FPS, 177 kare çıktı üretti ve `content_kind=animasyon` raporladı. Aynı 177 kare 1280×720 karşılaştırmasında bicubic baseline 38.8455 dB PSNR / 0.9581 SSIM, 104Vision 36.6936 dB / 0.9609 ölçüldü. PSNR baseline lehine, SSIM az farkla 104Vision lehine; sonuçlar karışık ve genel kalite üstünlüğü kanıtlamıyor. CPU işleme 11.11 kare/s ölçüldü. Metodoloji, FFmpeg komutları, SHA-256 ve atıf `benchmarks/reference-video/README.md` içinde.
- CC0 yaya alanı klibinde ilk heuristik, tek karedeki düşük doygunluk/düz alan sinyali nedeniyle “gerçek çekim → animasyon” profil geçişi yaptı. Kök neden düşük doygunluğun tek başına animasyon kanıtı sayılmasıydı. Eşik, daha kuvvetli düz-alan/çizgi-sanat kanıtı isteyecek şekilde daraltıldı. Güncel CLI aynı 125 kareyi işlerken `gerçek çekim` sınıfında kaldı ve sıfır profil geçişi raporladı. Bicubic ile aynı 1080p referans kıyasında CPU 33.3140 / 0.878511, 104Vision 33.4335 / 0.890478 PSNR/SSIM verdi. RTX 2050/Vulkan GPU yolu 2560×1440 işledi; GPU DR füzyonu öncesi çıktının 1080p'ye ölçeklenmiş metriği 33.3442 / 0.888570 oldu. GPU DR füzyonundan sonra bu metrikler 33.3478 / 0.888664 ölçüldü. Önbellek sonrası eski üç koşu medyanı GPU 6.07 FPS / 22.39 MP/s, CPU 10.75 FPS / 22.28 MP/s idi. GPU DR füzyonundan sonraki üç 1440p koşu 9.84 FPS medyan verdi. CPU 1080p hedefi kullandığından bu FPS'ler doğrudan backend üstünlüğü göstermez. Altı önceki lisanslı fotoğraf/anime etiketi korunurken Big Buck Bunny yine animasyon olarak sınıflandırıldı. Bu klip sonuçları genellenebilir kalite iddiası değildir.
- CLI JSON kare başına ortalama NR/SR/DR ve toplam motor sürelerini raporlar. Füzyon öncesi tanı koşusunda CPU 1080p 72.18 ms (NR 11.83, SR 30.21, DR 30.14); Vulkan 1440p 127.98 ms (NR 12.66, SR 65.25, DR 50.06) ölçüldü. GPU SR wall ölçüsü aktarım, dispatch, bekleme ve readback'i kapsar; yalnız shader süresi değildir. GPU DR, radius-2 CPU referansıyla 2e-4 bileşen toleransında karşılaştırıldı ve aynı command submission içinde SR'den sonra çalıştırıldı. Füzyon sonrası tanı koşusu toplam 66.76 ms/kare verdi (NR 12.85, SR+DR GPU wall 53.91, ayrı CPU DR 0). CLI JSON'daki `gpu_dr_fused_into_sr_wall` alanı bu yorumun uygulanması gerektiğini gösterir. Çıktı boyutları eşit olmadığından süreler doğrudan backend kıyası değildir.
- Uyumlu ses/altyazı akışlarını kopyalama ve dekode edilen video karelerinin PTS zamanlarını MKV çıktısına taşıma. Altı karelik VFR fixture, 2 saniyelik ortak başlangıç ofseti ve 1.023 saniyelik test sesiyle A/V başlangıçlarını doğruluyor. Yüksek hassasiyetli MP4 fixture'dan MKV'ye dönüşümde ölçülen PTS hatası 0,5 ms altında; FFmpeg host muxer'ı 1 ms zaman tabanı seçiyor. Daha geniş konteyner ve codec matrisi henüz yok.
- Windows'ta seçilen video için kapsamı belirli Tauri asset playback yolu vardır. Codec reddedilirse SDR için FFmpeg kaynak videodan canlı JPEG kareleri akıtır; UI kareleri WebGL2 shader'ından geçirir. Çıktı 1280×720 ile, FFmpeg iki decoder iş parçacığıyla ve kuyruk iki kareyle sınırlıdır; kullanıcı akışı iptal edebilir. MPEG-4 entegrasyon fixture'ı beş kare üretti. Son diagnostic EXE'de sentetik 5 saniyelik 640×360 SDR MPEG-4 klibi codec reddi fallback'ine geçti, değişen kareler sonuna kadar gösterildi ve arayüz 24 FPS raporladı. Kontrollerin canvas altında kalması düzeltildi ve FFmpeg konsol penceresi gizlendi. Codec benzerlik ölçümünde iki lisanslı kısa klip için MJPEG q:v 3, q:v 5'ten yüksek SSIM verdi; ölçümler `benchmarks/reference-video/README.md` içinde. Bu testler gerçek shader algı kalitesini, sesi, uzun klipleri veya farklı codec'leri kapsamaz; HDR renk yönetimi yoktur. Diğer işletim sistemlerinde mevcut asset-playback yolu kapalıdır.
- Dil seçimi yerel olarak saklanır; ana menü/ayarlar ile video önizleme, metadata, oynatma kontrolleri ve yaygın oynatma hataları, render, HDR/VFR uyarıları ve ilerleme etiketleri Türkçe, İngilizce ve Azerbaycanca sunulur. Fotoğraf/link açıklamaları, daha az görülen bazı işleme hataları, geçmiş ve Hakkında yardım metinleri hâlâ sabit Türkçe metinler içerir.
- Eklenen deneysel canlı video yolu, WebView'in yerel video öğesinden WebGL2 shader'ına kare akışı verir; Catmull–Rom bicubic örnekleme, düz alanlarda düşük güçlü adaptif chroma yumuşatma ve büyütmede yerel luma aralığına clamp edilen sınırlı kenar ayrıntısı düzeltmesi uygular. Codec fallback'i FFmpeg MJPEG karelerini Tauri olaylarıyla iletir. Gösterim canvas'ı 2,1 MP ile sınırlıdır ve çizilen FPS gerçek ölçülür. WebGL2 başlatma/çizim hatasında yerel video yüzeyine düşer. Bu, 104Vision NR→SR→DR Rust motoru ya da dışa aktarma değildir; codec reddi ve sentetik fixture üzerindeki kare akışı doğrulandı, gerçek video algı kalitesi hâlâ bekliyor.
- Video için "Yüksek kalite render" seçeneği mevcut akışın tüm kareleri Rust motorundan geçirip MKV'ye yazan beklemeli yoludur. Kalite kaynakları, geleneksel interpolasyon kullanır; 360p girdide gerçek yüksek çözünürlüklü ayrıntı vaat etmez. Daha güçlü öğrenilmiş SR modeli için lisans ve ağırlık koşulları açıkça çözülmelidir.
- HDR metadata algılama; renk yönetimli yol bulunmadığından HDR videoyu işleme engeli ve önizlemenin doğruluk uyarısı.
- İsteğe bağlı deneysel kare üretimi, CFR kaynaklarda ara kare ekleyerek çıktıyı 2× FPS ile üretir; 120 FPS üzeri ve HDR kaynaklarda kapalıdır. Hareketli şekil fixture testi kare sayısı, ses kopyası ve süreyi doğrular; gerçek içeriklerde artefakt/kalite çalışması henüz yoktur.

## Adaptif içerik sınıflandırması

9 Aralık 2026'da sınıflandırma, altı lisanslı referans görsel üzerinde denetlendi. İlk heuristik şehir fotoğrafını anime, kurşun kalem anime portresini gerçek çekim olarak etiketliyordu. Düz ama orta doygunluklu sahnelerde çizgi sanatı varsayımına ek kanıt şartı getirildi; yoğun dokulu, düşük doygunluklu ve düşük düz-alanlı örneklerde gerçek çekim etiketi yerine güvenli genel profil seçiliyor. Aynı altı görselde güncel sonuçlar: üç fotoğraf gerçek çekim; iki anime anime; kurşun kalem portresi belirsiz. Bu küçük ve tür başına üç örnekli küme bir doğruluk garantisi değildir. Daha geniş, farklı stilleri ve gri tonlu fotoğrafları içeren etiketli setle eşik ayarı gerekir.

## Önemli riskler ve borçlar

1. Kök `LICENSE` artık manifestteki Apache-2.0 metnini içeriyor ve 12 Rust workspace paketinin lisans metadatası tamam. Tekrarlanabilir envanter 503 üçüncü taraf Cargo paketini, Windows runtime ağacındaki 295 paketi ve 76 npm paketini listeliyor. Telif yetkisi, MPL kaynak/notice dağıtımı, haricî FFmpeg/codec ve model ağırlığı koşulları release öncesi ayrıca doğrulanmalı.
2. Video seek ve gelişmiş oynatım zinciri henüz ürün kapsamına alınmadı. VFR zamanlarının korunması kısa FFmpeg 9.0.2 fixture'ında doğrulandı; diğer FFmpeg sürümleri, konteynerler ve ses/altyazı codec'leriyle matris testi gerekiyor.
3. Daha temsilî fotoğraf/anime/video kalite seti, temporal ölçümler, uzun video bellek ölçümü ve iptal/senkronizasyon senaryoları gerekiyor. Altı lisanslı görselde (üç fotoğraf, üç anime; 2×, üç tekrar) CPU/GPU SR ölçüldü. Bir şehir time-lapse, bir animasyon ve bir yaya klibinde CPU karşılaştırması var; bunlar içerik çeşitliliği, doğal düşük çözünürlüklü ground truth ve temporal/perceptual metrikler açısından sınırlı. Sonuçlar `benchmarks/reference-corpus/README.md`, `benchmarks/reference-video/README.md` ve `target/sr-corpus-results-20261209/` altında.
4. HDR işleme, URL medyasını işleme, SDK ve kurulum paketi tamamlanmadı. YouTube bağlantısı yalnızca resmi oynatıcıyla görüntülenir. Oyun FPS entegrasyonu eklenmedi; yalnızca tamamlanmış kareleri sonradan yakalamak render işini azaltmaz. ANR'nin lisans ve erişilebilir runtime/API durumu çözülmeden ona bağlanılamaz.
5. CLI video kare üretimi deneysel ve CPU tabanlıdır; video SDR kaynaklarla sınırlandırılmıştır.
6. `docs/_probe.*`, `_probe*` ve `ANR-FG-V.B20/_probe_sub.txt` inceleme sırasında görülen probe kalıntılarıdır. Güvenli envanter için bu analizde silinmediler.
7. Tauri bundle şu an devre dışı; uygulama derlenebilir olsa da kurulum paketi/release anlamına gelmiyor.

## Önerilen geliştirme sırası

1. Güncel kaynaklar için Windows masaüstü açılışını ve temel görsel/video akışını doğrula.
2. Video oynatma ve çıktı seçimi durumlarını gerçek örnek medya üzerinde kontrol et; codec/izin hatalarını kullanıcıya açıkça göster.
3. VFR zaman damgası aktarımını daha uzun dosyalarda ve farklı başlangıç zamanı, konteyner, codec ve altyazı kombinasyonlarında ölç.
4. Temsilî, lisansı uygun veri setiyle SR/NR/DR kalite ve hız raporu hazırla; benchmark metodolojisini sabitle.
5. Model ağırlıkları, dış araçlar, lisans dosyası ve bağımlılık envanteri netleşmeden dağıtım paketi üretme.

## Ana referanslar

- Proje durumu: [`ROADMAP.md`](../ROADMAP.md)
- Uygulama ve geliştirme komutları: [`README.md`](../README.md)
- Teknik kararlar: [`architecture/decisions.md`](architecture/decisions.md)
- Teknoloji/lisans araştırması: [`research/technology-landscape.md`](research/technology-landscape.md)
- Güvenlik sınırları: [`SECURITY.md`](../SECURITY.md)
- ANR'nin yerel açıklaması ve kodu kamuya açık kaynak kopyasına dahil edilmez; lisans ve API değerlendirme notları bu klasörde tutulur.
