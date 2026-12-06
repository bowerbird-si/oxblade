<?php

declare(strict_types=1);

use Illuminate\Auth\GenericUser;
use Illuminate\Contracts\Console\Kernel;
use Illuminate\Foundation\Application;
use Illuminate\Http\Request;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\Blade;
use Illuminate\Support\Facades\Context;
use Illuminate\Support\Facades\Gate;
use Illuminate\Support\Facades\View;
use Illuminate\View\ViewException;

require __DIR__.'/vendor/autoload.php';
require __DIR__.'/fixtures.php';

final class Wp23ParityDestination
{
    public function __invoke(): string
    {
        return '';
    }
}

$falseWarnings = $argc === 6 && ctype_digit($argv[5]) && (int) $argv[5] <= 48 ? (int) $argv[5] : null;
$corpus = ($argc === 5 || $falseWarnings !== null) && $argv[1] === '--corpus';
$case = $corpus ? null : ($argc === 2 ? realpath($argv[1]) : false);
if (! $corpus && ($case === false || ! is_dir($case))) {
    fwrite(STDERR, "Usage: php render.php CASE_DIRECTORY or --corpus VIEW_ROOT FILE ANONYMOUS_TAG [FALSE_ARRAY_WARNINGS]\n");
    exit(2);
}

date_default_timezone_set('UTC');
setlocale(LC_ALL, 'C');
ini_set('precision', '14');
ini_set('serialize_precision', '-1');
ini_set('display_errors', 'stderr');
error_reporting(E_ALL);

$compiled = sys_get_temp_dir().'/oxblade-'.bin2hex(random_bytes(12));
if (! mkdir($compiled, 0700)) {
    exit(2);
}
mkdir($compiled.'/cache', 0700);
register_shutdown_function(static function () use ($compiled): void {
    foreach (array_merge(glob($compiled.'/cache/*'), glob($compiled.'/*.php')) as $file) {
        unlink($file);
    }
    rmdir($compiled.'/cache');
    rmdir($compiled);
});

try {
    $setup = ! $corpus && is_file("$case/setup.json") ? fixtureObject("$case/setup.json") : new stdClass;
    $app = Application::configure(basePath: __DIR__)->create();
    $app->useBootstrapPath($compiled);
    if (isset($setup->translation)) {
        $app->useLangPath("$case/lang");
    }
    $app->make(Kernel::class)->bootstrap();
    $app->instance('env', $setup->environment ?? 'production');
    config([
        'app.env' => $app->environment(),
        'app.debug' => false,
        'app.locale' => $setup->translation->locale ?? 'en',
        'app.fallback_locale' => $setup->translation->fallback ?? config('app.fallback_locale'),
        'app.timezone' => 'UTC',
        'session.driver' => 'array',
        'view.paths' => [],
        'view.compiled' => $compiled,
        'logging.default' => 'stderr',
    ]);
    $app->setLocale(config('app.locale'));
    Carbon::setTestNow('2026-12-04 10:00:00 UTC');
    \Carbon\CarbonImmutable::setTestNow(Carbon::getTestNow());

    $request = Request::create($setup->url ?? 'https://example.test/places', 'GET');
    $app->instance('request', $request);
    app('url')->setRequest($request);

    $session = app('session')->driver();
    $session->replace(fixtureValue($setup->session ?? new stdClass));
    if (isset($setup->old_input)) {
        $session->flashInput(fixtureValue($setup->old_input));
    }
    $request->setLaravelSession($session);

    if (isset($setup->user)) {
        auth()->guard()->setUser(new GenericUser(fixtureValue($setup->user)));
    }
    foreach ($setup->abilities ?? [] as $ability => $allowed) {
        Gate::define($ability, static fn (?GenericUser $user): bool => $allowed);
    }
    Context::add(fixtureValue($setup->context ?? new stdClass));

    if ($corpus) {
        View::addLocation($argv[2]);
    } else {
        View::addLocation("$case/views");
        foreach ($setup->prepend_locations ?? [] as $directory) {
            View::prependLocation("$case/$directory");
        }
        Blade::anonymousComponentPath("$case/views/components");
        Blade::directive('money', static fn ($expression) => "<?php echo number_format($expression, 2).' €'; ?>");
        Blade::if('weekend', static fn ($day): bool => in_array($day, ['Sat', 'Sun'], true));
        if (($setup->register ?? null) === 'extensions') {
            Blade::directive('pair', static fn ($expression) => "<?php echo implode(':', [$expression]); ?>");
            Blade::bindDirective('badge', function ($expression) {
                return "<?php echo '<b>'.e($expression).'</b>'; ?>";
            });
            Blade::prepareStringsForCompilationUsing(static fn ($source) => str_replace('WP14_ORIGINAL', 'WP14_PREPARED', $source));
            Blade::precompiler(static fn ($source) => str_replace('WP14_PREPARED', 'WP14_COMPILED', $source));
            Blade::extend(static fn ($view) => preg_replace('/(?<!@)\{\{\s*\$ECHO_SOURCE\s*\}\}/', "{{ 'ECHO_SOURCE_REWRITTEN' }}", $view));
            Blade::stringable(static fn (ArrayObject $amount) => '<'.$amount['cents'].'>');
            View::creator('widgets.*', static fn ($view) => $view->with('label', 'created'));
            View::composer('widgets.*', static fn ($view) => $view->with([
                'label' => $view->getData()['label'].' and composed',
                'amount' => new ArrayObject(['cents' => 100]),
            ]));
        }
        require __DIR__.'/registrations.php';
        if (($setup->vite ?? null) === 'case-manifest') {
            $app->usePublicPath("$case/public");
        }
        if (($setup->register ?? null) === 'wp23-urls') {
            \Illuminate\Support\Facades\Route::get('/destination', Wp23ParityDestination::class);
            \Illuminate\Support\Facades\Route::getRoutes()->refreshActionLookups();
        }
        $data = array_map(fixtureValue(...), get_object_vars(fixtureObject("$case/data.json")));
        if (($setup->register ?? null) === 'methods') {
            $data = fixtureMethods($data);
        }
    }
} catch (Throwable $error) {
    fwrite(STDERR, 'Fixture setup failed: '.get_class($error).': '.$error->getMessage()."\n");
    exit(2);
}

$warnings = [];
$errorHandler = null;
$errorHandler = set_error_handler(static function (int $level, string $message, string $file, int $line) use (&$warnings, &$errorHandler): mixed {
    if (($level & error_reporting()) !== 0) {
        $warnings[] = ['level' => $level, 'message' => $message];
    }

    return $errorHandler === null ? false : $errorHandler($level, $message, $file, $line);
});

$failure = null;
$html = '';
try {
    if ($corpus) {
        $html = $argv[4] === ''
            ? View::file($argv[3])->render()
            : Blade::render('<x-'.$argv[4].' />');
    } else {
        $view = View::file("$case/template.blade.php", $data);
        if (isset($setup->shared_section_views)) {
            $factory = View::getFacadeRoot();
            // Hold the factory open as a surrounding view would, so that
            // Laravel does not flush after each individual render.
            $factory->incrementRender();
            try {
                foreach ($setup->shared_section_views as $name) {
                    $html .= $factory->make($name, $data)->render();
                }
                $html .= $view->render();
            } finally {
                $factory->flushState();
            }
        } elseif ($setup->sections ?? false) {
            $sections = $view->renderSections();
            $html = json_encode(array_map(null, array_keys($sections), array_values($sections)), JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR);
        } elseif (property_exists($setup, 'fragments')) {
            $html = $view->fragmentsIf($setup->fragment_if ?? true, $setup->fragments);
        } else {
            $html = isset($setup->fragment)
                ? $view->fragmentIf($setup->fragment_if ?? true, $setup->fragment)
                : $view->render();
        }
    }
} catch (Throwable $error) {
    while ($error instanceof ViewException && $error->getPrevious() !== null) {
        $error = $error->getPrevious();
    }
    $failure = $error;
} finally {
    restore_error_handler();
}

foreach ($warnings as $warning) {
    fwrite(STDERR, "PHP diagnostic {$warning['level']}: {$warning['message']}\n");
}
$actualError = $failure === null ? null : get_class($failure);
$expectedError = $setup->expected_error ?? null;
$expectedWarnings = array_map(
    static fn (stdClass $warning): array => ['level' => $warning->level, 'message' => $warning->message],
    $setup->expected_warnings ?? [],
);
if ($corpus && $falseWarnings !== null) {
    $expectedWarnings = array_fill(0, $falseWarnings, [
        'level' => E_DEPRECATED,
        'message' => 'Automatic conversion of false to array is deprecated',
    ]);
}
if ($actualError !== $expectedError || $warnings !== $expectedWarnings) {
    if ($failure !== null) {
        fwrite(STDERR, "$actualError: {$failure->getMessage()}\n");
    }
    fwrite(STDERR, 'Expected error '.($expectedError ?? 'none')." and ".count($expectedWarnings)." PHP diagnostics\n");
    exit(1);
}

// Only a completed render is an oracle result. A view can abort with status 0.
fwrite(STDOUT, ($corpus ? "OXBLADE CORPUS\n" : '').$html);
