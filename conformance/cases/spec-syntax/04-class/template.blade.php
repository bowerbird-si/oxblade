<div @class(['ui-panel-body', 'is-flush' => $flush])></div>
<span @class(['ui-pill', 'tone-'.$tone => $tone])></span>
<select name="currency">
    @foreach ($currencies as $code)
        <option value="{{ $code }}" @selected($code === $current)>{{ $code }}</option>
    @endforeach
</select>
<input type="checkbox" name="remote" @checked($remote)>
