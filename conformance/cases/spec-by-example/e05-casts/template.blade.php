<h{{ (int) $level }}>{{ $title ?: 'Untitled' }}</h{{ (int) $level }}>
<span class="{{ $active ? 'is-on' : 'is-off' }}">{{ (string) $count }} · {{ (bool) $flag ? 'yes' : 'no' }} · {{ (int) '12abc' }} · {{ (float) '2.50' }}</span>
