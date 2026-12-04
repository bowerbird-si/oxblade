<p>{{ Number::format(-12345.125, 2, null, 'fr_FR') }}</p>
<p>{{ Number::percentage(12.34, 0, 1, 'de_DE') }}</p>
<p>{{ Number::currency(1234.5, 'JPY').'|'.Number::currency(-1234.5, 'EUR', 'fr_FR', 1) }}</p>
<p>{{ Number::spell(-42).'|'.Number::spell(12, after: 12).'|'.Number::spellOrdinal(21).'|'.Number::ordinal(-23) }}</p>
<p>{{ json_encode([Number::parseInt('1,234'), Number::parseFloat('.75'), Number::parse('2147483648', NumberFormatter::TYPE_INT32), Number::parse('2147483648', NumberFormatter::TYPE_INT64)]) }}</p>
<p>{{ Number::fileSize(2560, 1).'|'.Number::abbreviate(999.5).'|'.Number::forHumans(1e18) }}</p>
<p>{{ json_encode([Number::trim(12.0), Number::clamp(-12, 0, 10), Number::pairs(10, 5)]) }}</p>
