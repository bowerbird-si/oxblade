<?php

declare(strict_types=1);

namespace OxbladeOracle;

final class ExchangeRates
{
    public function convert(int $amount, string $from, string $to): int
    {
        if ([$from, $to] !== ['EUR', 'USD']) {
            throw new \InvalidArgumentException('Fixture exchange rate covers EUR to USD');
        }

        return $amount + intdiv($amount, 10);
    }
}
