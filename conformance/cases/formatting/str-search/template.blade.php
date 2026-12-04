<p>{{ Str::beforeLast($text, '/').'|'.Str::afterLast($text, '/') }}</p>
<p>{{ Str::between($text, '/', '/').'|'.Str::betweenFirst($text, '/', '/') }}</p>
<p>{{ Str::chopStart($text, ['no/', 'caf/']).'|'.Str::chopEnd($text, ['no', '/Fin']) }}</p>
<p>{{ json_encode([Str::length($text), Str::position($text, '東'), Str::position($text, 'missing'), Str::charAt($text, 100)]) }}</p>
<p>{{ Str::substr($text, 4, -4).'|'.Str::take($text, -3).'|'.Str::wrap('é', '[' ,']') }}</p>
<p>{{ json_encode([Str::contains($text, 'fin', true), Str::containsAll($text, ['東', '/']), Str::doesntContain($text, 'x'), Str::is(['miss*', 'CAF/*FIN'], $text, true), Str::startsWith($text, ''), Str::isAscii($text)]) }}</p>
<p>{{ Str::excerpt('keep the éléphant here', 'ÉLÉPHANT', ['radius' => 3, 'omission' => '…']) }}</p>
<p>{{ json_encode([Str::isJson('{"a":1}'), Str::isUrl('https://例子.中国/パス'), Str::isUuid('00000000-0000-0000-0000-000000000000', 'nil'), Str::isUlid('01ARZ3NDEKTSV4RRFFQ69G5FAV')]) }}</p>
<p>{{ json_encode(Str::parseCallback('Controller@show')) }}</p>
