<script type="application/json">@json($payload)</script>
<script>let x = @js(($payload));</script>
<div data-json='@json($payload)' x-data="{ x: @js($payload) }"></div>