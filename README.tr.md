# Stunt

**Üretim verisinin şekli, üretim verisi olmadan.**

Stunt, üretim veritabanından küçük ve ilişkisel olarak eksiksiz bir dilimi test ya da geliştirme veritabanına kopyalar; kişisel verileri yolda maskeler. Kopyadaki her yabancı anahtar bir satırı gösterir. Maskelenen her değer her tabloda, her çalıştırmada ve her veritabanında aynıdır; birleştirmeler (join) ve test verileri bozulmaz. Üretimden kişisel veri çıkmaz.

[English](README.md)

```console
$ export STUNT_KEY=...            # maskeleme anahtarı, gizli bilgi deposunda durur
$ stunt run -c stunt.toml --report report.json
```

## Nasıl çalışır

1. **Kök satırlar** `where` ve `limit` ile okunur.
2. Seçilen her satırın **üst satırları** her zaman eklenir; hiçbir yabancı anahtar boşa düşmez.
3. Köklerin **alt satırları** `children` düzey derinliğe kadar eklenir: müşteri siparişleriyle gelir.
4. **Maskeleme** biten dilimde yapılır. Anahtar bir sütundaki kural, ona başvuran her sütuna taşınır.
5. **Yazma**, [trueup](https://github.com/onerkoray/trueup) planlayıcısıyla yapılır: eklemeler yabancı anahtarlara göre sıralanır, döngüler ertelenmiş kısıtlarla çözülür.

Yapılandırma, kurallar ve rapor biçimi için [İngilizce README](README.md).

## Maskeleme kuralları

`email`, `first_name`, `last_name`, `full_name`, `digits` (biçimi koruyarak rakamları değiştirir), `luhn` (geçerli kontrol hanesi), `iban` (ülke kodu korunur, kontrol haneleri yeniden hesaplanır), `hash`, `const:<metin>`, `null`, `keep`.

Aynı değer, aynı kural ve aynı anahtarla her zaman aynı sonuca döner. Anahtar olmadan eşleme yeniden üretilemez ve geri çevrilemez. Rapor anahtarın kendisini değil, yalnızca kimliğini (`key_id`) içerir.

## Motorlar

Bu sürümde PostgreSQL ve SQLite, her iki yönde. MySQL, MariaDB ve SQL Server v0.3'te.

## Lisans

Apache-2.0.
