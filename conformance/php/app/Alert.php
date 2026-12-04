<?php

declare(strict_types=1);

namespace OxbladeOracle;

use Illuminate\View\Component;
use Illuminate\View\View;

final class Alert extends Component
{
    public function __construct(public string $type = 'info', public ?string $message = null) {}

    public function isError(): bool
    {
        return $this->type === 'error';
    }

    public function shouldRender(): bool
    {
        return $this->message !== null;
    }

    public function render(): View
    {
        return view('components.alert');
    }
}
