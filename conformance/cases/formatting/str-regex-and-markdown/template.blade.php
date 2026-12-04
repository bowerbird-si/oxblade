<p>{{ Str::match($pattern, $text).'|'.Str::of($text)->match($pattern) }}</p>
<p>{{ json_encode(Str::matchAll($pattern, $text)->all()) }}</p>
<p>{{ json_encode(Str::isMatch(['/missing/u', $pattern], $text)) }}</p>
<p>{{ Str::replaceMatches($pattern, '[$1]', $text, 1) }}</p>
<p>{{ Str::of($text)->replaceMatches($pattern, fn ($hit) => '['.$hit[1].']') }}</p>
<p>{{ Str::replaceMatches(['/a/', '/b/'], ['b', 'c'], 'aab', 1) }}</p>
<p>{{ Str::markdown('**é** <em>café</em>', ['html_input' => 'strip']) }}</p>
<p>{{ Str::of('~~no~~ **yes**')->inlineMarkdown() }}</p>
