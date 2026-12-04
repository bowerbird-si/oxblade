<?php

declare(strict_types=1);

namespace OxbladeOracle;

final class IconMap
{
    public static function tint(?string $icon): string
    {
        return $icon === '🌍' ? 'blue' : 'neutral';
    }
}
