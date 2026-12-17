<div class="wrap bench-page">
  <div class="eyebrow">RC1 performance <i></i> <?= h($report['date']) ?></div>
  <h1>Worker benchmarks</h1>
  <p class="lead">Phrust’s in-process workers served 4.1% more requests per second on Symfony and 3.1% more on Laravel than FrankenPHP workers. Each result is the median of five 10-second runs after warmup. The Laravel throughput ranges overlapped.</p>
  <?= plainLink(REPO.'/blob/HEAD/docs/1.0.1.md#release-checks','1.0.1 · Compare with 1.0.0 and review the worker soak tests','up') ?>
  <?= plainLink('/benchmarks/modes','RC2 · Magento with FPC off, plus Symfony and Laravel with AMPHP') ?>
  <div class="lab-grid">
    <section class="chart-card">
      <div class="section-top">
        <h2>Worker mode</h2>
        <?php require ROOT.'/views/frameworks.php' ?>
      </div>
      <div class="metric-tabs">
        <?php foreach (METRICS as $code=>$spec): ?>
          <a data-metric="<?= $code ?>" data-caption="<?= $spec[3] ?>" href="?framework=<?= $framework ?>&amp;metric=<?= $code ?>" <?= $metric===$code ? 'aria-current="true"' : '' ?>><?= $spec[0] ?></a>
        <?php endforeach ?>
      </div>
      <?php require ROOT.'/views/chart.php' ?>
      <p class="chart-caption" aria-live="polite">
        <?php foreach ($report['routes'] as $key=>$route): ?>
          <span data-route="<?= $key ?>" <?= $framework===$key ? '' : 'hidden' ?>><?= h($route['framework']) ?> <code><?= h($route['path']) ?></code></span>
        <?php endforeach ?>
        · <span id="direction"><?= METRICS[$metric][3] ?></span>
      </p>
    </section>
    <section class="lab-spec">
      <h2>Test setup</h2>
      <dl>
        <div><dt>PHP</dt><dd><?= h($report['php']) ?></dd></div>
        <div><dt>Workers per server</dt><dd><?= $report['workers'] ?></dd></div>
        <div><dt>Persistent connections</dt><dd><?= $report['connections'] ?></dd></div>
        <div><dt>Transport</dt><dd>HTTP/1.1 loopback</dd></div>
        <div><dt>OPcache / JIT</dt><dd>On / Off</dd></div>
      </dl>
      <?= plainLink('#method','Read the methodology','down') ?>
      <?= plainLink('/compare','Compare worker isolation') ?>
      <?= plainLink('/benchmarks/emcube','24-hour emCube soak test') ?>
      <?= plainLink('/benchmarks/soak','Eight-hour worker soak test') ?>
      <?= plainLink('/docs/amphp#measurements','RC2 AMPHP results (experimental)') ?>
    </section>
  </div>
  <section class="rounds" id="rounds">
    <div class="section-top">
      <h2>Individual runs</h2>
      <div class="downloads"><a class="button" href="/benchmarks.csv" download><?= icon('download',16) ?> CSV</a><a class="button" href="/benchmarks.json"><?= icon('code',17) ?> JSON</a></div>
    </div>
    <?php foreach ($report['routes'] as $key=>$route): ?>
      <div data-route="<?= $key ?>" <?= $framework===$key ? '' : 'hidden' ?>>
        <p><?= h($route['framework'].' · '.$route['path']) ?> · Latency in milliseconds</p>
        <div class="table-wrap" tabindex="0">
          <table>
            <thead><tr><th>Round</th><th>Server</th><th>Requests</th><th>Req/s</th><th>PSS (MiB)</th><th>Cycles/req</th><th>CPU µs/req</th><th>p50</th><th>p95</th><th>p99</th></tr></thead>
            <tbody>
              <?php for ($index=0; $index<$report['samples']; ++$index): ?>
                <?php foreach ($route['servers'] as $server=>$series): $r = $series['runs'][$index]; ?>
                  <tr><td><?= $r['round'] ?></td><td><?= h($server) ?></td><td><?= number_format($r['requests']) ?></td><td><?= number_format($r['rps']) ?></td>
                    <?php foreach (['pss_mib','cycles_per_request','cpu_us','p50_ms','p95_ms','p99_ms'] as $field): ?><td><?= number_format($r[$field],METRICS[$field][2]) ?></td><?php endforeach ?>
                  </tr>
                <?php endforeach ?>
              <?php endfor ?>
            </tbody>
          </table>
        </div>
      </div>
    <?php endforeach ?>
  </section>
  <div class="lab-notes">
    <section id="method">
      <h2>How we measured</h2>
      <p>Phrust 1.0.0-rc1 used in-process PHP threads. FrankenPHP 1.12.7 ran in worker mode. We alternated the server order on an <?= h($report['processor']) ?>, with CPUs <?= h($report['server_cpus']) ?> for servers and <?= h($report['client_cpus']) ?> for the load generator.</p>
      <p>Linux perf counted hardware cycles across the server’s threads. We divided the cycles and process CPU time by successful responses in each run. Both exclude the load generator. Memory is proportional set size (PSS), which divides shared pages among processes. We sampled it immediately after each run, so peaks may be higher.</p>
      <p>We checked HTTP status, client errors and response sizes during each run. We verified normalized response bodies and worker boot IDs before and after the benchmark. The latency figures are medians of the per-run percentiles.</p>
      <?= plainLink(REPO.'/blob/HEAD/docs/benchmark-method.md','Reproduce the measurements','up') ?>
    </section>
    <section>
      <h2>What this measures</h2>
      <p>These routes skip sessions and the shared store. We matched PHP versions, worker counts and OPcache settings. Phrust loaded 36 extensions and FrankenPHP loaded 78. They also differed in automatic global initialization and implicit output flushing. These differences can affect memory and CPU usage.</p>
      <p>The benchmark used a separate PHP 8.5.9 ZTS build to match FrankenPHP. The downloadable Phrust release includes PHP 8.5.13 ZTS.</p>
      <p>Small differences can fall within run-to-run variation. For an application with database queries, templates or session writes, test a representative route with matching PHP versions and extensions.</p>
      <?= plainLink('/testing#benchmark','Benchmark your own app') ?>
    </section>
  </div>
  <section class="update-note">
    <div class="eyebrow">Worker isolation</div>
    <h2>What happens if a worker crashes?</h2>
    <p>Both servers in this test run PHP threads in one process. A native crash can stop the whole server. Phrust also offers separate worker processes for independent recovery. The earlier process-worker tests used a different request path.</p>
    <?= plainLink(REPO.'/blob/HEAD/docs/benchmark-history.md','Browse earlier experiments and corrections','up') ?>
  </section>
  <?php require ROOT.'/views/soak-preview.php' ?>
</div>
