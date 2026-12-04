<form method="POST" action="/places/lisbon/feedback">
    @method('PUT')
    <input name="email" value="{{ $email }}" @class(['input', 'is-invalid' => $errors->has('email')]) @required(true) @readonly($locked)>
    @error('email')<p class="error">{{ $message }}</p>@enderror
    <select name="months">@foreach ([1, 3, 6] as $m)<option @selected($m === $months)>{{ $m }}</option>@endforeach</select>
    <button @disabled($locked) @style(['opacity: .5' => $locked, 'cursor: pointer'])>Send</button>
    <script>window.locked = @bool($locked);</script>
</form>
