<?php

declare(strict_types=1);

use Illuminate\Foundation\Vite;
use Illuminate\Support\Facades\Blade;
use Illuminate\Support\Facades\Route;
use OxbladeOracle\Alert;

Blade::component('alert', Alert::class);

foreach ([
    'home' => '/',
    'libraries.index' => '/libraries',
    'libraries.country' => '/libraries/{country}',
    'places.show' => '/places/{country}/{city}',
    'feedback.edit' => '/feedback/{review}/edit',
] as $name => $uri) {
    Route::get($uri, static fn (): string => '')->name($name);
}
Route::getRoutes()->refreshNameLookups();

Blade::include('row', 'fixtureRow');
Blade::anonymousComponentPath($case.'/views/packages', 'fixture');

if (($setup->double_encode ?? true) === false) {
    Blade::withoutDoubleEncoding();
}

if (($setup->vite ?? null) === 'manifest') {
    $app->usePublicPath(__DIR__.'/public');
} elseif (($setup->vite ?? null) === 'hot') {
    app(Vite::class)->useHotFile(__DIR__.'/vite-hot.txt');
}
