<form method="POST" action="/settings" class="settings">
    @csrf
    @method('PUT')
    <x-demo-card title="Profile">
        <x-demo-input label="Display name" class="field" name="name" :value="old('name', $user->name)" required />
        @error('name')<p class="error">{{ $message }}</p>@enderror
        <x-demo-input label="Website" class="field" name="website" type="url" :value="old('website', $user->website)" />
        <x-slot name="footer">
            <label><input type="checkbox" name="public" @checked(old('public', $user->public))> Public profile</label>
        </x-slot>
    </x-demo-card>
    <x-demo-card title="Home base">
        <select name="city">
            @foreach ($cities as $slug => $name)
                <option value="{{ $slug }}" @selected(old('city', $user->city) === $slug)>{{ $name }}</option>
            @endforeach
        </select>
        <p>{{ trans_choice('{0} No saved cities|{1} One saved city|[2,*] :count saved cities', count($user->saved)) }}</p>
    </x-demo-card>
    <x-demo-button type="submit" :disabled="$errors->any()">Save</x-demo-button>
</form>
