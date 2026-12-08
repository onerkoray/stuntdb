# Stunt ve KVKK

> Bu belge hukuki görüş değildir. Stunt'ın ne yaptığını ve ne yapmadığını, 6698 sayılı Kişisel Verilerin Korunması Kanunu (KVKK) ve ilgili mevzuat açısından nerede durduğunu açıklar. Kendi işleme faaliyetinizin hukuka uygunluğunu veri sorumlusu olarak siz değerlendirirsiniz; gerektiğinde bir hukukçuya danışın.

[English](privacy.md)

## Kısa özet

- Stunt bir **araçtır**; veri sorumlusu ya da veri işleyen değildir. Kopyayı kim çalıştırıyorsa, işlemenin veri sorumlusu odur (KVKK m.3).
- Stunt veriyi **yalnızca verdiğiniz kaynaktan okur ve yalnızca verdiğiniz hedefe yazar**. Ağ üzerinden başka hiçbir yere veri göndermez; telemetri, kullanım istatistiği veya uzaktan günlük yoktur.
- Maskelenmiş kopya **anonim değildir, takma adlandırılmıştır.** Maskeleme anahtarı elinizde durdukça, bilinen bir değerin maskesi yeniden hesaplanabilir. Kopya bu yüzden **kişisel veri olmaya devam eder** ve KVKK'nın bütün yükümlülükleri ona da uygulanır.
- Sertifika, yazmadan önce sızıntı, maskelenmemiş kişisel veri ve yeniden tanımlama riskini ölçer; bir kontrol düşerse hiçbir şey yazılmaz. Sertifika ve rapor kaynak verisi içermez.

## Neden "anonim" demiyoruz

Kişisel Verilerin Silinmesi, Yok Edilmesi veya Anonim Hale Getirilmesi Hakkında Yönetmelik (RG 28.10.2017, 30224) m.10/1'e göre anonim hale getirme, verinin **başka verilerle eşleştirilse dahi** kimliği belirli veya belirlenebilir bir kişiyle ilişkilendirilemeyecek hale getirilmesidir. Stunt'ın anahtarlı kuralları (`email`, `full_name`, `digits`, `luhn`, `iban`, `tckn`, `hash`) aynı değeri her yerde aynı maskeye çevirir; bu, test verisinin tutarlı kalması için gereklidir ama aynı zamanda anahtar sahibinin eşleştirme yapabileceği anlamına gelir. Ayrıca maskelenmemiş sütunlar (posta kodu, doğum yılı, cinsiyet gibi) birlikte bir kişiyi belirleyebilir.

Bu nedenle sertifika her kopyaya bir **sınıf** yazar:

| Sınıf | Anlamı |
| --- | --- |
| `pseudonymised` | Anahtarlı kurallar kullanıldı. Kişisel veridir. |
| `masked_without_key` | Yalnızca `null` ve `const` kullanıldı. Maskelenmemiş sütunlar kişiyi belirleyebilir; aksi gösterilene kadar kişisel veri sayın. |
| `not_masked` | Hiçbir şey maskelenmedi. Kaynak kadar kişisel veridir. |

Stunt hiçbir kopyaya `anonymous` sınıfı vermez: bir aracın, göremediği dış verilerle eşleştirmeye karşı kesin güvence vermesi mümkün değildir. Anonimliğe yaklaşmak istiyorsanız aşağıdaki "Anonimliğe yaklaşmak" bölümüne bakın.

## Kanun maddelerine göre kontrol listesi

| Konu | Ne yapmalısınız | Stunt'ın katkısı |
| --- | --- | --- |
| Genel ilkeler (m.4): amaçla bağlantılı, sınırlı ve ölçülü işleme | Test için gereken en küçük dilimi seçin. | `[[root]]` `where`/`limit`, `follow.children`, `follow.skip` ile yalnızca gereken satırlar kopyalanır. |
| İşleme şartları (m.5) | Kopyalamanın hukuki dayanağını belirleyin. | Karar sizindir; Stunt bunu değerlendirmez. |
| Özel nitelikli veriler (m.6): sağlık, din, ceza mahkûmiyeti, biyometrik vb. | Bu sütunları kopyaya hiç almayın ya da `null` ile maskeleyin. | `null` kuralı; sertifikanın `unmasked_pii` kontrolü sütun adı ve değerlere bakar ama özel nitelikli veriyi her zaman tanıyamaz, bu sütunları siz listeleyin. |
| Silme, yok etme, anonim hale getirme (m.7, Yönetmelik) | Test kopyalarını da saklama ve imha politikanıza dahil edin; işi bitince silin. | `--report` ve `--certificate` hangi kopyanın ne zaman, hangi anahtarla oluşturulduğunu kayda geçirir (anahtarın kendisi değil, kimliği). |
| Yurt dışına aktarım (m.9) | Hedef veritabanı Türkiye dışındaysa (bulut bölgesi dahil) aktarım şartlarını sağlayın. | Stunt yalnızca verdiğiniz hedefe yazar; hedefin nerede olduğunu siz seçersiniz. |
| Aydınlatma (m.10) ve ilgili kişi hakları (m.11) | Bir kişi silme talep ettiğinde test kopyalarını da kapsayın. | Deterministik maske, kaynak değerden kopyadaki karşılığını bulmanızı sağlar (anahtarla). |
| Veri güvenliği (m.12) | Kaynak, hedef, anahtar, betik ve raporlara erişimi sınırlayın. | Aşağıdaki "Güvenlik" bölümü. |

## Güvenlik

- **Anahtar:** `STUNT_KEY` (ya da `mask.key_env` ile seçtiğiniz değişken) en az 16 bayt olmalı ve bir gizli bilgi deposunda tutulmalıdır. Anahtar asla rapora, sertifikaya veya hata mesajına yazılmaz; raporda yalnızca geri çevrilemeyen kimliği (`key_id`) bulunur.
- **Bağlantı adresleri:** Rapordaki kaynak ve hedef adreslerinden parolalar çıkarılır. Adresleri komut satırına yazmak yerine `STUNT_SOURCE` ve `STUNT_TARGET` ortam değişkenlerini kullanın; komut satırı başka kullanıcılara görünebilir.
- **Betikler:** `--script` maskelenmiş veriyi ve maskelenmemiş sütunları düz SQL olarak yazar. Bu dosya da kişisel veri içerir; erişimini sınırlayın ve işi bitince silin.
- **Hata mesajları:** Stunt'ın kendi hata mesajları değer içermez. Veritabanı sunucularının hata mesajları ise (örneğin benzersizlik ihlali) bir değeri gösterebilir; CI günlüklerinizin kimlere açık olduğunu gözden geçirin.
- **Hedef:** Test ve geliştirme ortamları çoğu zaman üretimden daha zayıf korunur. Maskelenmiş kopya da kişisel veri olduğu için hedefe üretimdeki erişim kurallarının benzerini uygulayın.

## Anonimliğe yaklaşmak

Kopyayı anonim hale yaklaştırmak isteyenler için:

1. Kopya alındıktan sonra **anahtarı yok edin** ve bir daha aynı anahtarla kopya almayın. Bu, tutarlı yenilemeyi (aynı değerin aynı maskeye dönmesini) de bitirir.
2. Kimliği belirleyebilecek sütunları **yarı tanımlayıcı** olarak `[certificate] quasi_identifiers` altına yazın ve `k` ile `max_below_k` eşiklerini sıkılaştırın.
3. Serbest metin alanlarını (`not`, `açıklama`) `null` ile maskeleyin; sızıntı taraması metin içindeki e-posta ve numaraları yakalar ama adları yakalayamaz.
4. Sonucun anonim sayılıp sayılmayacağını KVKK Kurumu'nun silme, yok etme ve anonim hale getirme rehberindeki yöntemler ışığında değerlendirin.

KVKK m.28/1-b, kişisel verilerin resmi istatistik ile anonim hâle getirilmek suretiyle araştırma, planlama ve istatistik gibi amaçlarla işlenmesini Kanun'un kapsamı dışında tutar. Takma adlandırılmış bir test kopyası bu istisnaya girmez.

## Test verileri

Bu depodaki bütün örnek ve test verileri uydurmadır: adlar ve e-postalar `.test`, `example.com`, `example.org` gibi ayrılmış alan adlarını kullanır, telefon numaraları `000` ile başlayan kullanılmayan aralıktadır. Kart numarası `4111 1111 1111 1111` kart ağlarının yayımladığı test numarası, IBAN örnekleri IBAN kaydının yayımladığı örneklerdir. TC Kimlik No örneği `10000000146`, yalnızca kontrol hanesi algoritmasını sınamak için kullanılan, yaygın olarak yayımlanmış bir test değeridir. Gerçek bir kişiye ait veriyi bu depoya eklemeyin; böyle bir katkı reddedilir.

## Kaynaklar

- [Madde ve gerekçesiyle 6698 sayılı Kanun, KVKK Kurumu bilgi notu](https://www.kvkk.gov.tr/Icerik/5388/Madde-ve-Gerekcesi-ile-Kisisel-Verilerin-Korunmasi-Kanunu-Bilgi-Notu-ve-Kisisel-Verilerin-Korunmasina-Iliskin-Terimler-Sozlugu)
- [Kişisel Verilerin Silinmesi, Yok Edilmesi veya Anonim Hale Getirilmesi Hakkında Yönetmelik](https://www.kvkk.gov.tr/Icerik/5441/KISISEL-VERILERIN-SILINMESI-YOK-EDILMESI-VEYA-ANONIM-HALE-GETIRILMESI-HAKKINDA-YONETMELIK)
- [KVKK Kurumu rehberleri](https://www.kvkk.gov.tr/Icerik/2030/rehberler)
