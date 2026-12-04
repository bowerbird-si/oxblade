<p>{{ in_array('pt', $codes) ? 'has PT' : 'no PT' }} · {{ count($codes) }} · {{ implode('-', $codes) }} · {{ ucfirst($word) }} · {{ str_replace('-', ' ', $slug) }} · {{ trim($padded) }} · {{ str_contains($slug, 'visa') ? 'visa' : '' }}</p>
<p>{{ array_sum($nums) }} · {{ max($nums) }} · {{ min($nums) }} · {{ abs(-4) }} · {{ floor(2.7) }} · {{ ceil(2.1) }}</p>
<p>{!! nl2br(e($note)) !!}</p>
