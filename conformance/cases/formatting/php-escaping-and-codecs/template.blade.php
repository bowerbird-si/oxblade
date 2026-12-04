<p>{{ nl2br($text, false) }}</p>
<p>{{ strip_tags($text, ['b']) }}</p>
<p>{{ htmlspecialchars($text, ENT_QUOTES | ENT_HTML5, 'UTF-8', false) }}</p>
<p>{{ htmlentities('é ©') }}</p>
<p>{{ html_entity_decode('&eacute;&#x1f642;') }}</p>
<p>{{ http_build_query(['q' => '東京 +', 'tags' => ['a', 'b'], 'exclude' => null], '', '&', PHP_QUERY_RFC3986) }}</p>
<p>{{ urlencode('a b+é').'|'.rawurldecode('a+b%20%C3%A9') }}</p>
<p>{{ base64_encode('東京').'|'.base64_decode('5p2x5Lqs', true) }}</p>
<p>{{ crc32('é').'|'.bin2hex('é') }}</p>
<p>{{ json_encode(array_values(unpack('C*', sprintf('%.1s', 'é')))) }}</p>
