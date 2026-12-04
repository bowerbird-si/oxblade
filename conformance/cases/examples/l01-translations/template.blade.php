<p>{{ __('Welcome back, :name', ['name' => $name]) }} · {{ __('Welcome back, :Name', ['name' => $name]) }}</p>
<p>@choice('{0} No cities|{1} One city|[2,*] :count cities', $n) · {{ trans_choice('{0} No cities|{1} One city|[2,*] :count cities', 0) }}</p>
