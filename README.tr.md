# Stunt

[![stunt-cli on crates.io](https://img.shields.io/crates/v/stunt-cli)](https://crates.io/crates/stunt-cli)

**Üretim verisinin şekli, üretim verisi olmadan.**

Stunt, üretim veritabanından küçük ve ilişkisel olarak eksiksiz bir dilimi test ya da geliştirme veritabanına kopyalar; kişisel verileri yolda maskeler. Kopyadaki her yabancı anahtar bir satırı gösterir. Maskelenen her değer her tabloda, her çalıştırmada ve her veritabanında aynıdır; birleştirmeler (join) ve test verileri bozulmaz. Stunt yalnızca sizin verdiğiniz hedefe yazar; başka hiçbir yere veri göndermez.

[English](README.md)

```console
$ export STUNT_KEY=...            # maskeleme anahtarı, gizli bilgi deposunda durur
$ stunt run -c stunt.toml --report report.json
```

## Kurulum

İşletim sistemine uygun paketi [son sürümden](https://github.com/onerkoray/stuntdb/releases/latest) indir. Arşivi açmadan önce yanındaki `.sha256` dosyasıyla doğrula. Kurulumu `stunt --version` ile kontrol et.

`stunt` komutunu crates.io üzerinden Rust 1.89 veya üzeriyle kurabilirsin.

```console
cargo install --locked stunt-cli --version 0.6.0
stunt --version
```

## Nasıl çalışır

1. **Kök satırlar** `where` ve `limit` ile okunur.
2. Seçilen her satırın **üst satırları** her zaman eklenir; hiçbir yabancı anahtar boşa düşmez.
3. Köklerin **alt satırları** `children` düzey derinliğe kadar eklenir: müşteri siparişleriyle gelir.
4. **Maskeleme** biten dilimde yapılır. Anahtar bir sütundaki kural, ona başvuran her sütuna taşınır.
5. **Sertifika** yazmadan önce kopyayı ölçer: kopuk anahtar, metin içinde bile kalmış kaynak değeri, maskelenmemiş kişisel veri görünümlü sütun (e-posta, telefon, kart, IBAN, TC Kimlik No), k-anonimlik, biçim geçerliliği, tutarlılık, dağılım sapması. Bir kontrol düşerse hiçbir şey yazılmaz, çıkış kodu 3 olur; CI'da kopya yayılmadan durur.
6. **Yazma**, [trueup](https://github.com/onerkoray/trueup) planlayıcısıyla yapılır: eklemeler yabancı anahtarlara göre sıralanır, döngüler ertelenmiş kısıtlarla çözülür.

Yapılandırma, kurallar ve rapor biçimi için [İngilizce README](README.md).

## Maskeleme kuralları

`email`, `first_name`, `last_name`, `full_name`, `digits` (biçimi koruyarak rakamları değiştirir), `luhn` (geçerli kontrol hanesi), `iban` (ülke kodu korunur, kontrol haneleri yeniden hesaplanır), `tckn` (iki kontrol hanesi doğru, geçerli bir TC Kimlik No), `hash`, `const:<metin>`, `null`, `keep`.

Aynı değer, aynı kural ve aynı anahtarla her zaman aynı sonuca döner. Anahtar olmadan eşleme yeniden üretilemez ve geri çevrilemez. Rapor anahtarın kendisini değil, yalnızca kimliğini (`key_id`) içerir.

Sızıntı taraması kaynak değerlerini saklamaz; maskelenen orijinallerin anahtarlı özetlerini tutar ve kopyadaki hücreleri bunlarda arar. Kopya yalnızca sertifika geçtiğinde oluşur ve sertifika kaynak verisi içermez.

## Motorlar

PostgreSQL, MySQL, MariaDB, SQL Server ve SQLite, her yönde: 25 sıralı motor çiftinin hepsi CI'da yabancı anahtar döngüsü, kendine başvuru ve bileşik anahtar içeren bir şemada sınanır. Hedef şema önceden var olabilir ya da `--create-schema` eksik tabloları kaynaktan oluşturur: anahtarlar ve yabancı anahtarlar korunur, tipler hedef motora eşlenir; varsayılan değerler, kontroller, indeksler ve hesaplanan sütunlar alınmaz.

## Tazeleme

`--refresh` önceki bir kopyayı yerinde günceller: dilime giren satırları ekler, çıkanları siler, değişenlerin yalnızca değişen sütunlarını günceller. Maskeler deterministik olduğu için değişmemiş satırlar hiçbir şey yazdırmaz; tazelenmiş kopya sıfırdan alınmış bir kopyayla birebir aynıdır. İlk kopyadaki maskeleme anahtarını kullanın.

## KVKK

Maskelenmiş kopya **anonim değil, takma adlandırılmıştır**: anahtarı elinde tutan, bilinen bir değerin maskesini yeniden hesaplayabilir; maskelenmemiş sütunlar da bir kişiyi belirleyebilir. Kopya kişisel veri olmaya devam eder ve her sertifika bunu `classification` alanına yazar. Stunt telemetri göndermez, anahtar rapora, sertifikaya veya hata mesajına yazılmaz.

Üretim verisi kopyalamadan önce [docs/kvkk.md](docs/kvkk.md) belgesini okuyun; güvenlik sorunları için [SECURITY.md](SECURITY.md). Bu belgeler hukuki görüş değildir.

## Lisans

Apache-2.0.
