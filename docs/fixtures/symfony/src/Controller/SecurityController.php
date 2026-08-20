<?php

namespace App\Controller;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\Routing\Attribute\Route;
use Symfony\Component\Security\Http\Authentication\AuthenticationUtils;

/**
 * Everything the phrust session-isolation tests need to see, in plain text:
 * who Symfony thinks you are, which session it read that from, and which
 * worker process answered.
 */
class SecurityController extends AbstractController
{
    /**
     * A browsable index, so the demo explains itself without DevTools.
     *
     * The interesting part is the fetch loop: it reads the X-Phrust-Boot header
     * off a dozen responses and counts the distinct values. Under worker mode
     * that number is the child count, because each child booted the kernel once
     * and kept it. Under request-cycle the header is absent, because there is no
     * booted kernel to name.
     */
    #[Route('/', name: 'app_home', methods: ['GET'])]
    public function home(): Response
    {
        $html = <<<'HTML'
<!doctype html>
<meta charset="utf-8">
<title>phrust · Symfony worker demo</title>
<style>
  :root { color-scheme: light dark; --fg: #16161a; --bg: #fbfbfa; --dim: #6b6b76;
          --line: #e2e2dd; --accent: #b4451f; }
  @media (prefers-color-scheme: dark) {
    :root { --fg: #e8e8e3; --bg: #17171a; --dim: #9a9aa4; --line: #2c2c31; }
  }
  body { margin: 0; padding: 3rem 1.5rem; background: var(--bg); color: var(--fg);
         font: 15px/1.6 ui-sans-serif, system-ui, sans-serif; }
  main { max-width: 46rem; margin: 0 auto; }
  h1 { font-size: 1.4rem; margin: 0 0 .3rem; letter-spacing: -.01em; }
  p.sub { color: var(--dim); margin: 0 0 2rem; }
  a { color: var(--accent); }
  table { border-collapse: collapse; width: 100%; margin: 0 0 2rem; }
  td { padding: .55rem .5rem; border-top: 1px solid var(--line); vertical-align: top; }
  td:first-child { width: 9rem; font-family: ui-monospace, monospace; }
  button { font: inherit; padding: .5rem 1rem; border: 1px solid var(--line);
           border-radius: 6px; background: transparent; color: var(--fg); cursor: pointer; }
  #out { margin-top: 1.2rem; font-family: ui-monospace, monospace; font-size: 13.5px;
         white-space: pre-wrap; color: var(--dim); }
  strong { color: var(--fg); }
</style>
<main>
  <h1>Symfony on phrust</h1>
  <p class="sub">The same application, served two ways. This page is Symfony.</p>

  <table>
    <tr><td><a href="/whoami">/whoami</a></td><td>who Symfony thinks you are, which session, which worker pid</td></tr>
    <tr><td><a href="/login">/login</a></td><td>the real form — <strong>alice</strong>/<strong>alice-secret</strong> (admin), <strong>bob</strong>/<strong>bob-secret</strong></td></tr>
    <tr><td><a href="/admin">/admin</a></td><td>alice 200 · bob 403 · anonymous redirected</td></tr>
    <tr><td><a href="/logout">/logout</a></td><td>back to anonymous</td></tr>
  </table>

  <button id="probe">Send 12 requests, count the kernels</button>
  <div id="out"></div>
</main>
<script>
document.getElementById('probe').onclick = async (event) => {
  const out = document.getElementById('out');
  event.target.disabled = true;
  out.textContent = 'requesting…';
  const boots = new Map();
  let missing = 0;
  for (let i = 0; i < 12; i++) {
    const response = await fetch('/whoami', { cache: 'no-store' });
    const boot = response.headers.get('x-phrust-boot');
    const served = response.headers.get('x-phrust-requests');
    if (boot) boots.set(boot, served); else missing++;
  }
  event.target.disabled = false;
  if (missing === 12) {
    out.textContent =
      '12 requests, no X-Phrust-Boot header.\n\n' +
      'This is request-cycle mode: the kernel is rebuilt for every request, so\n' +
      'there is no booted kernel to name. Same as php-fpm.';
    return;
  }
  const lines = [...boots].map(([boot, served]) => `  ${boot}  served ${served}`);
  out.textContent =
    `12 requests answered by ${boots.size} booted kernel(s):\n` + lines.join('\n') +
    `\n\nWorker mode: each child booted Symfony once and kept it.\n` +
    `Reload and press again — the counters keep climbing, the ids do not change.`;
};
</script>
HTML;

        return new Response($html, Response::HTTP_OK, ['Content-Type' => 'text/html; charset=utf-8']);
    }

    #[Route('/login', name: 'app_login', methods: ['GET', 'POST'])]
    public function login(AuthenticationUtils $utils): Response
    {
        return $this->render('security/login.html.twig', [
            'last_username' => $utils->getLastUsername(),
            'error' => $utils->getLastAuthenticationError(),
        ]);
    }

    #[Route('/logout', name: 'app_logout')]
    public function logout(): never
    {
        throw new \LogicException('Intercepted by the firewall.');
    }

    #[Route('/whoami', name: 'app_whoami', methods: ['GET'])]
    public function whoami(Request $request): Response
    {
        return $this->plain($request, 'WHOAMI');
    }

    #[Route('/admin', name: 'app_admin', methods: ['GET'])]
    public function admin(Request $request): Response
    {
        return $this->plain($request, 'ADMIN');
    }

    private function plain(Request $request, string $area): Response
    {
        $user = $this->getUser();
        $session = $request->getSession();

        return new Response(
            sprintf(
                "area=%s user=%s roles=%s session=%s pid=%d\n",
                $area,
                $user?->getUserIdentifier() ?? 'anonymous',
                implode('|', $user?->getRoles() ?? []) ?: '-',
                $session->isStarted() ? $session->getId() : '-',
                getmypid(),
            ),
            Response::HTTP_OK,
            ['Content-Type' => 'text/plain; charset=utf-8'],
        );
    }
}
