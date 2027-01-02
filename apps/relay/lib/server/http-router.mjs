import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { createServer as createTlsServer } from 'node:https';
import { sendAppPage, sendLatestRelease } from '../app-page.mjs';
import { sendConnectPage } from '../connect-page.mjs';
import { handleFeedbackRequest } from '../feedback-http.mjs';
import { handlePairCodeRequest } from '../pair-codes.mjs';
import { handleHookRequest } from '../relay-hook.mjs';
import { handleMediaRequest } from '../relay-media-proxy.mjs';
import { handleClaimRequest, handleClientRegistration } from '../relay-pairing.mjs';
import { serveStatic } from '../relay-static-gate.mjs';
import { handleWebPushRequest, isWebPushRequest } from '../web-push-http.mjs';

export function createListener(handler, tlsCert, tlsKey) {
  return tlsCert && tlsKey
    ? createTlsServer({ cert: readFileSync(tlsCert), key: readFileSync(tlsKey) }, handler)
    : createServer(handler);
}

// An async handler settles outside the synchronous guard, so it gets its own
// terminator: no unhandled rejection, and the caller still answers.
function failRequest(request, response, label) {
  return (error) => {
    console.error(`[relay] ${label} failed:`, error?.message || error);
    try {
      if (response.headersSent) response.end();
      else {
        response.writeHead(500, { 'Content-Type': 'text/plain; charset=utf-8' }).end('Internal error.');
      }
    } catch {
      try {
        request.destroy();
      } catch {
        /* already gone */
      }
    }
  };
}

function routeRequest(relay, request, response) {
  const {
    store,
    liveDesktops,
    liveHooks,
    claims,
    pairCodes,
    hookLimiter,
    unauthorizedLimiter,
    maxHookPending,
    renderer,
  } = relay;
  const url = request.url || '';
  if (url.split('?')[0] === '/readyz') {
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      response.writeHead(405).end();
      return;
    }
    const ready = relay.rendererReadiness();
    response
      .writeHead(ready.statusCode, {
        'Content-Type': 'application/json',
        'Cache-Control': 'no-store',
      })
      .end(request.method === 'HEAD' ? undefined : JSON.stringify(ready.body));
    return;
  }
  if (url.split('?')[0] === '/feedback') {
    handleFeedbackRequest(relay.feedback, request, response).catch(failRequest(request, response, 'feedback'));
    return;
  }
  // Public webhook ingress bypasses the pairing-token gate: callers are
  // external services (GitHub, Stripe); authentication is the per-endpoint
  // HMAC signature verified on the agent side.
  if (url.startsWith('/hook/')) {
    handleHookRequest(liveHooks, hookLimiter, maxHookPending, request, response);
    return;
  }
  // Pairing v2: redeem a 6-digit code, probe a host, and the public browser
  // entry page. None of them grants access; the desktop still approves.
  if (url.startsWith('/pair-code/')) {
    handlePairCodeRequest(
      { pairCodes, liveDesktops, store, presenceLimiter: relay.presenceLimiter },
      request,
      response
    ).catch(failRequest(request, response, 'pair code'));
    return;
  }
  const target = url.split('?')[0];
  if (target === '/app' || target === '/app/') {
    sendAppPage(request, response);
    return;
  }
  if (target === '/app/latest.json') {
    sendLatestRelease(request, response);
    return;
  }
  if (target === '/connect' || target === '/connect/') {
    sendConnectPage(request, response);
    return;
  }
  // Relay-owned Web Push: the sender key and per-PC subscription associations.
  if (isWebPushRequest(url)) {
    handleWebPushRequest({ webPush: relay.webPush, store, unauthorizedLimiter }, request, response).catch(
      failRequest(request, response, 'web push')
    );
    return;
  }
  if (url === '/client/register' || url.startsWith('/client/register?')) {
    handleClientRegistration(store, unauthorizedLimiter, request, response, claims).catch(
      failRequest(request, response, 'client registration')
    );
    return;
  }
  // Approval handoff: the only surface a credential-less container may use,
  // and it grants nothing without the desktop's answer.
  if (url === '/claim' || url.startsWith('/claim/') || url.startsWith('/claim?')) {
    handleClaimRequest({ store, liveDesktops, claims, unauthorizedLimiter, pairCodes }, request, response).catch(
      failRequest(request, response, 'claim request')
    );
    return;
  }
  // Media is a byte lane: it answers before the app shell so a gallery tile
  // or a video seek never rides the phone's RPC socket.
  if (url.startsWith('/media/')) {
    handleMediaRequest(store, liveDesktops, unauthorizedLimiter, request, response);
    return;
  }
  // Optional loopback dev/preview proxy: completely inactive unless PAGE_HOST is set.
  if (relay.pageHost) {
    if (target === '/healthz') {
      response.writeHead(200, { 'Content-Type': 'application/json' }).end('{"status":"ok"}');
      return;
    }
    relay.pageHost.handleHttp(store, unauthorizedLimiter, request, response);
    return;
  }
  serveStatic(renderer, store, unauthorizedLimiter, request, response);
}

// Last line of defence for the unauthenticated HTTP surface: a throw here
// would otherwise take the process down and let any caller crash-loop the
// relay for the whole fleet.
export function guardedHttpHandler(relay) {
  return (request, response) => {
    try {
      routeRequest(relay, request, response);
    } catch (error) {
      console.error('[relay] request failed:', error?.message || error);
      try {
        response.writeHead(500, { 'Content-Type': 'text/plain; charset=utf-8' }).end('Internal error.');
      } catch {
        try {
          request.destroy();
        } catch {
          /* already gone */
        }
      }
    }
  };
}
