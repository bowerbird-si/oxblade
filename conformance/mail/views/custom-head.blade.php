<x-mail::layout>
<x-slot:head>
<style>
@media screen and (max-width: 500px) { p { color: red; } }
p, .notice { color: navy; font-weight: normal; }
.notice { color: purple !important; }
.notice { color: orange; }
section > p:last-of-type { background-color: #eee; }
</style>
<link rel="stylesheet" href="https://example.test/no-fetch.css">
</x-slot:head>

<section>
<p>Before</p><p class="notice" style="color: green; font-weight: bold">Café &quot;plus&quot; &nbsp;<br>more</p>
</section>

Markdown with ![café](https://example.test/image.png), &gt; and `code`.
</x-mail::layout>
