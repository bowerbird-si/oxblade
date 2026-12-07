<?php

declare(strict_types=1);

use Carbon\CarbonImmutable;
use Illuminate\Support\Collection;
use Illuminate\Support\HtmlString;
use Illuminate\Support\MessageBag;
use Illuminate\Support\ViewErrorBag;

function fixtureObject(string $path): stdClass
{
    $value = json_decode(file_get_contents($path), false, 512, JSON_THROW_ON_ERROR);
    if (! $value instanceof stdClass) {
        throw new InvalidArgumentException("$path must contain a JSON object");
    }

    return $value;
}

function fixtureValue(mixed $value): mixed
{
    if (is_array($value)) {
        return array_map(fixtureValue(...), $value);
    }
    if (! $value instanceof stdClass) {
        return $value;
    }

    $fields = get_object_vars($value);
    if (count($fields) === 1) {
        $key = array_key_first($fields);
        $payload = $fields[$key];

        switch ($key) {
            case '$collection':
                return new Collection(fixtureValue($payload));
            case '$html':
                return new HtmlString($payload);
            case '$object':
                return (object) array_map(fixtureValue(...), get_object_vars($payload));
            case '$errors':
                $bags = new ViewErrorBag;
                foreach ($payload as $name => $messages) {
                    $bags->put($name, new MessageBag((array) $messages));
                }

                return $bags;
            case '$paginator':
                return new \Illuminate\Pagination\LengthAwarePaginator(
                    fixtureValue($payload->items),
                    $payload->total,
                    $payload->per_page,
                    $payload->current_page,
                    ['path' => $payload->path ?? request()->url()],
                );
            case '$date':
                return fixtureDate($payload);
        }
    }

    return match ($fields['t'] ?? null) {
        'int' => isset($fields['v']) ? (int) $fields['v'] : throw new InvalidArgumentException('Missing integer value'),
        'float' => fixtureFloat($fields),
        'map' => fixtureMap($fields['v']),
        'date' => fixtureDate($fields['v']),
        default => array_map(fixtureValue(...), $fields),
    };
}

function fixtureDate(string $text): CarbonImmutable
{
    if (preg_match('/^(.*)\[([^\]]+)\]$/', $text, $parts)) {
        return (new CarbonImmutable($parts[1]))->setTimezone($parts[2]);
    }

    return new CarbonImmutable($text);
}

/** @param array{bits?: string, v?: string} $fields */
function fixtureFloat(array $fields): float
{
    if (isset($fields['bits'])) {
        if (! preg_match('/\A[0-9a-f]{16}\z/i', $fields['bits'])) {
            throw new InvalidArgumentException('Float bits must be 16 hexadecimal digits');
        }

        return unpack('E', hex2bin($fields['bits']))[1];
    }

    return match ($fields['v']) {
        'NAN' => NAN,
        'INF' => INF,
        '-INF' => -INF,
        '-0' => -0.0,
        default => (float) $fields['v'],
    };
}

/** @param list<array{int|string, mixed}> $pairs */
function fixtureMap(array $pairs): array
{
    $result = [];
    foreach ($pairs as [$key, $value]) {
        $result[$key] = fixtureValue($value);
    }

    return $result;
}

/** Receiver fixtures for the spec's example of registering methods on view-model types. */
function fixtureMethods(array $data): array
{
    if (isset($data['action'])) {
        $data['action'] = new readonly class ($data['action'])
        {
            public function __construct(private array $attributes) {}

            public function getExtraAttributes(): array
            {
                return $this->attributes;
            }
        };
        return $data;
    }

    $data['city'] = new readonly class ($data['city'])
    {
        public function __construct(private array $scores) {}

        public function scoreFor(string $factor): ?float
        {
            return $this->scores[$factor] ?? null;
        }
    };
    $data['mission'] = new readonly class ($data['mission']['name'])
    {
        public function __construct(private string $name) {}

        public function label(): string
        {
            return $this->name;
        }
    };
    $data['user'] = new readonly class ($data['user']['admin'])
    {
        public function __construct(private bool $admin) {}

        public function isAdmin(): bool
        {
            return $this->admin;
        }
    };

    return $data;
}
