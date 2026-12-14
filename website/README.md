# phrust.dev

A server-rendered PHP site for developers and coding agents. The website has
no runtime dependencies beyond Phrust and its PHP library. No Composer, Node
build or database is required. The public directory contains the front
controller and static assets. Keep the rest of the folder outside the web root.

## Preview with Docker

From the repository root on Linux, run

```bash
./website/serve.sh
```

Open [the local preview](http://127.0.0.1:8197). The script uses the repository
development image and release binary, building them when missing. During
serving it mounts the binary and the site read-only. Stop with Ctrl+C.
Use a different port or try an in-process build with

```bash
PORT=8198 ZTS=1 ./website/serve.sh
```

Use `REBUILD=1` after changing the Rust server. To reload PHP changes, restart
the preview. Each resident worker loads the routing functions, content and
benchmark data once.

## Run with an installed Phrust binary

From this directory, run the bundled release or a source build with its matching libphp.

```bash
phrust serve --config phrust.toml
```

The example binds to `127.0.0.1:8080` and uses four worker processes.
Add `--listen 127.0.0.1:8197` to match the Docker preview port, or
`--in-process` with a ZTS binary to use PHP threads. For a request-cycle
preview without the worker config, use

```bash
phrust serve --docroot public --listen 127.0.0.1:8197
```

For hosting, place a TLS reverse proxy in front of the private Phrust
listener. Set the working directory to this folder before launching.
Serve the site at the root of `https://phrust.dev`. The `ORIGIN` constant in
`src/ui.php` supplies the canonical URLs, sitemap and agent prompts.
[Browsers require HTTPS for .dev](https://www.registry.google/domains/dev/).

## Deployment and downloads

The production layout uses the service and Caddy configuration in `deploy/`.
Place `public/`, `src/`, `data/`, `views/`, `worker.php`, `phrust.toml` and
`bin/phrust` in a versioned directory under `/srv/phrust.dev/builds`. Point
`/srv/phrust.dev/current` at that directory and restart `phrust-site`. The
service uses two process workers and a private readiness listener. Check
`curl -fsS http://127.0.0.1:9090/ready` on the host and verify the HTTPS site.
For rollback, restore the previous symlink and restart the service.

Build downloadable binaries away from the web server. From the repository
root, run `website/deploy/build-release.sh` with Docker, the pinned Rust
toolchain and Python 3.11+. The builder verifies the PHP source digest and
links PHP into Phrust. The package includes licenses and third-party notices.
Publish the version directory from `target/website-release/` under
`/srv/phrust.dev/downloads/` before updating the version, binary hash suffix and pinned archive digest in
`public/install.sh`. Keep published archives immutable. Check the CLI and
extension versions in a clean Linux environment with no PHP installed.

## Content

- `src/site.php` routes requests. `public/index.php` and `worker.php` share
  the same response function.
- `data/guides.php` supplies the articles, including `data/configuration.php`.
  A section starts with a heading
  followed by paragraphs, language/code pairs or `['Table', rows]` blocks.
  The first table row contains headings. Inline backticks indicate code.
  Add the URL to `GUIDE_GROUPS` in `src/guides.php`.
  The same source generates the HTML, Markdown, full context, search index
  and sitemap.
- `data/compare.php` and `data/about.php` provide the comparison and author
  pages. The comparison reads medians from the benchmark report and cites
  the FrankenPHP version used for each observation. The crash diagram
  illustrates a process failure with CSS. Toggling it sends no requests.
  The author photo is a local copy of
  [Jakub Winkler’s GitHub avatar](https://github.com/jakwinkler).
- `data/worker-comparison/` contains the two PHP examples displayed at
  `/compare#worker-code`. Both HTML and Markdown read these files as text.
  Run `bash test.sh` in that directory with Phrust ZTS and FrankenPHP on
  your PATH. After changing any of the example files, rebuild the download
  from the same directory with
  `zip -X ../../public/assets/phrust-worker-comparison.zip README.md test.sh phrust/index.php frankenphp/index.php`.
  The gallery at `/compare#gallery` serves four PNGs from `public/assets/gallery/`.
- `data/benchmarks.json` contains 20 measured runs of the
  [RC1 worker benchmark](../docs/benchmarks.md#2026-12-13-rc1-worker-performance).
  Each run includes total hardware cycles, cycles per successful request,
  CPU time per request and server PSS. Compute medians across the five
  samples to three decimal places. The smoke test checks exports and medians.
- `data/soak.php` describes the [eight-hour RC1 soak](../docs/benchmark-history.md#2026-12-14-zts-worker-and-memory-cache-soak).
  The website ships independently of the rest of the checkout. Its
  `data/soak.json` mirrors the [archived summary](../bench/results/2026-12-14-zts-soak.json).
  The graph reads elapsed seconds and anonymous PSS from `data/soak.csv`
  once per PHP worker. The original measurements, script, checksums and
  offline report are in `public/assets/phrust-soak-2026-12-14.zip`.
  Extract the ZIP and run `python3 analyse.py --final` in the extracted
  folder to regenerate the summary and samples. The smoke test compares
  the graph and both exports with the archived logs.
- `views/` contains page templates. The small browser script adds panel
  switching, a search dialog, copy buttons and a persistent theme. All pages,
  filters and search results are accessible through regular links and forms.
- `public/assets/` includes original pixel artwork, locally hosted Geist
  and Geist Mono with OFL license files, and GitHub, Symfony and Laravel
  marks from [Simple Icons](https://simpleicons.org/). The respective
  projects own their trademarks.

## Machine-readable routes

| URL | Response |
|---|---|
| `/llms.txt` | Index of guides and data |
| `/llms-full.txt` | Complete website guides and benchmark summary |
| `/docs.md`, `/docs/workers.md`, `/testing.md`, `/agents.md` | Individual guides |
| `/benchmarks.md` | Method and medians |
| `/benchmarks/soak.md` | Eight-hour worker and cache test, limits and reproduction steps |
| `/benchmarks/soak.json`, `/benchmarks/soak.csv` | Per-run summaries and 1,917 samples from both servers |
| `/compare.md` | Process models, PHP sessions, example worker and throughput |
| `/about.md` | Author, project history and links |
| `/benchmarks.json`, `/benchmarks.csv` | All measured worker runs |
| `/search.json?q=workers` | Search results |
| `/sitemap.xml`, `/robots.txt` | Site discovery |

Guides and benchmarks also honor `Accept: text/markdown`. For example

```bash
curl -fsS -H 'Accept: text/markdown' http://127.0.0.1:8197/docs/workers
```

## Verification

After publishing an installer, test the actual download, a second install,
project initialization and all three supported request-cycle and worker
configurations in clean, memory-limited containers. These commands exercise
both root and regular users. Run them on a Linux x86-64 Docker host.

```bash
bash website/tests/install.sh
BASE=ubuntu:22.04 bash website/tests/install.sh
```

Run the following from the repository root against a running preview.
The smoke test needs Python 3.11+ and uses only the standard library. It
checks local links, assets, exports, benchmark medians and mixed responses
across concurrent clients.

```bash
python3 website/tests/smoke.py http://127.0.0.1:8197
```

The optional Chromium tests use Playwright. Install it in a temporary
directory to keep the runtime dependency-free.

```bash
tools=$(mktemp -d)
npm install --prefix "$tools" playwright
"$tools/node_modules/.bin/playwright" install chromium
NODE_PATH="$tools/node_modules" node website/tests/browser.cjs http://127.0.0.1:8197
```

The browser tests cover framework and latency filters, history, keyboard
search, copy actions, dark mode, mobile navigation and disabled JavaScript.
