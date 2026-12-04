<p>{{ Str::slug('Café Mañana & Co.').'|'.Str::headline('libraryCard').'|'.Str::ascii('São Tomé') }}</p>
<p>{{ Str::squish($text).'|'.Str::mask('éclair', '🙂', -4, 2) }}</p>
<p>{{ Str::padBoth('é', 4, '+-').'|'.Str::repeat('é', 2).'|'.Str::reverse('東京é') }}</p>
<p>{{ Str::replaceArray('?', ['é', null], '?+?').'|'.Str::swap(['aa' => 'x', 'a' => 'y'], 'aaa') }}</p>
<p>{{ json_encode(Str::substrReplace(['01' => 'éabc', 7 => '東京'], ['猫', 'é'], [1, -1], [1, 1]), JSON_UNESCAPED_UNICODE) }}</p>
<p>{{ Str::of('é')->prepend('(', 2)->append('!', 0, ')') }}</p>
<p>{{ Str::plural('criterion', 0).'|'.Str::counted('person', 1240).'|'.Str::limit('東京', 2) }}</p>
