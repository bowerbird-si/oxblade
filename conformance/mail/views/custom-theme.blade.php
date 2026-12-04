<x-mail::layout>
<x-slot:head>
<style>
p { color: blue; padding: 1px; }
.notice { color: red; }
</style>
</x-slot:head>

# Custom theme

<table cellspacing="0"><tr><td class="notice">The theme sets the color.</td><td></td></tr></table>

<p title="Say &quot;hi&quot; &amp; leave" style="color: green !important">Inline wins.</p>

<a href="https://example.test/café?q=a&amp;q=(&quot;b&quot;)">Non-ASCII URL</a>

</x-mail::layout>
