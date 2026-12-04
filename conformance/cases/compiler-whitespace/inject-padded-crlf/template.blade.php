A|@inject('rates', 'OxbladeOracle\ExchangeRates') 
{{ $rates->convert(100, 'EUR', 'USD') }} 
