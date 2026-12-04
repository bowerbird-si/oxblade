<script>window.big = @json($nums->filter(fn ($n) => $n > 1));</script>
<script>window.list = @json($nums->filter(fn ($n) => $n > 1)->values());</script>
