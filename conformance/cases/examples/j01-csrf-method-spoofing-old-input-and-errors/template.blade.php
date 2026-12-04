<form method="POST" action="/feedback">
    @csrf
    @method('PATCH')
    <input name="email" value="{{ old('email', $email) }}" @class(['input', 'is-invalid' => $errors->has('email')])>
    @error('email')<p class="error">{{ $message }}</p>@enderror
    <select name="months">@foreach ([1, 3, 6] as $m)<option value="{{ $m }}" @selected(old('months', 3) == $m)>{{ $m }}</option>@endforeach</select>
    <input type="checkbox" name="remote" @checked(old('remote'))>
</form>
