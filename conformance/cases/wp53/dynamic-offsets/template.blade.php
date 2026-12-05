{{ $chars['+01'] }}|{{ $chars[-2] }}|{{ $chars['2'] ?? 'missing' }}|{{ isset($chars['2suffix']) ? 'set' : 'unset' }}
{{ $map[$key] }}|{{ $map['a.b'] ?? 'missing' }}|{{ $map['a']['b'] }}|{{ $list['1'] }}|{{ $list[$key] ?? 'missing' }}
{{ $nil['x']['y'] ?? 'fallback' }}|{{ $missing['x'] ?? 'fallback' }}|{{ $map['nil'] ?? 'fallback' }}|{{ $list['missing'] ?? 'fallback' }}
@isset($chars[-1]) set @endisset|@isset($chars['9']) bad @endisset|@empty($chars[-1]) empty @endempty|@empty($chars['2suffix']) empty @endempty
{{ isset($list[1], $map['nil']) ? 'bad' : 'missing' }}|{{ empty($map['none']['missing']) ? 'empty' : 'bad' }}
{{ collect(['a.b' => 'collection'])['a.b'] ?? 'missing' }}|{{ collect(['a' => null])['a'] ?? 'missing' }}
{{ $list[true] }}|{{ $map[false] }}|{{ $chars['01'] }}|{{ isset('é'[0]) ? 'set' : 'unset' }}
