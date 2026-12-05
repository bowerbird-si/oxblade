{{ $attributes['data-name'] }}|{{ $attributes['missing'] ?? 'fallback' }}|{{ isset($attributes['data-zero']) ? 'set' : 'missing' }}|{{ empty($attributes['data-zero']) ? 'empty' : 'filled' }}
