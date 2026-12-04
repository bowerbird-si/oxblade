<p>{{ strlen($text).'|'.mb_strlen($text).'|'.mb_strwidth($text) }}</p>
<p>{{ substr($text, -3, 2).'|'.mb_substr($text, -3, 2) }}</p>
<p>{{ mb_strimwidth($text, 0, 3, '!') }}</p>
<p>{{ json_encode(mb_str_split($text, 2), JSON_UNESCAPED_UNICODE) }}</p>
<p>{{ str_pad('é', -1, '.').'|'.mb_str_pad('é', 4, '.-', STR_PAD_BOTH) }}</p>
<p>{{ wordwrap('aaa bb c', 3, '|').'|'.str_repeat('é', 0) }}</p>
<p>{{ implode(':', explode(',', 'one,two,three', -1)) }}</p>
<p>{{ str_ireplace(['AL', 'TA'], ['X', 'Y'], 'Alfa Beta') }}</p>
<p>{{ strtr('abc', ['ab' => 'é', 'a' => 'x']) }}</p>
<p>{{ ucfirst('école').'|'.mb_strtoupper('école') }}</p>
