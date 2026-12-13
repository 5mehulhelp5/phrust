<?php

declare(strict_types=1);

namespace Phrust;

final class InvalidKey extends \InvalidArgumentException implements \Psr\SimpleCache\InvalidArgumentException
{
}
