<script type="application/json" id="data">@json($payload)</script>
<script>window.pretty = @json($small, JSON_PRETTY_PRINT);</script>
<div x-data="{ tabs: @js($tabs), active: @js($active), none: @js([]) }"></div>
