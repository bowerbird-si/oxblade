@inject('rates', 'OxbladeOracle\ExchangeRates')
@use('OxbladeOracle\IconMap')
<p>{{ $rates->convert(100, 'EUR', 'USD') }} · <span class="tint-{{ IconMap::tint($icon) }}"></span></p>
