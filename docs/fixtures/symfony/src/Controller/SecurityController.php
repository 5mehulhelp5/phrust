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
