<?php
/* Router for `php -S`: the real include/polyseatd.php with test paths, only for tests/php/polyseatd.php (end-to-end checks). */
$dir = (string)getenv('PSU_TEST_DIR');
define('PSU_VAR_INI', $dir . '/var.ini');
define('PSD_RUN_FILE', $dir . '/run/polyseatd.json');
define('PSD_BASE_OVERRIDE', 'http://127.0.0.1:' . getenv('PSD_UPSTREAM_PORT'));
require __DIR__ . '/../../plugin/src/emhttp/include/polyseatd.php';
