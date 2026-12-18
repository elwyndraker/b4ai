// The agent's wallet as web3 apps see it. Runs in the page before its own
// scripts. It holds no keys and decides nothing: every request goes to the
// browser, which describes it, checks it and asks a person before signing.
(() => {
  const CALL = '__BINDING__';
  const RESOLVE = '__RESOLVE__';
  const CONFIG = __CONFIG__;
  // Take the bridge and hide it, in every frame, before page scripts run.
  const call = window[CALL];
  try { delete window[CALL]; } catch (_) {}
  // Only the top page gets a wallet; embedded frames (ads, widgets) don't.
  if (window.top !== window || typeof call !== 'function') return;

  const pending = new Map();
  let nextId = 1;
  Object.defineProperty(window, RESOLVE, {
    value: (id, ok, value) => {
      const p = pending.get(id);
      if (!p) return;
      pending.delete(id);
      if (ok) p.resolve(value);
      else p.reject(Object.assign(new Error(value.message), { code: value.code }));
    },
  });
  const send = (family, method, params) => new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    call(JSON.stringify({ id, family, method, params: params === undefined ? [] : params }));
  });
  const ICON = 'data:image/svg+xml;base64,' + btoa('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="6" fill="#1b1a17"/><text x="16" y="21" font-family="monospace" font-size="10" fill="#f3eee2" text-anchor="middle">b4AI</text></svg>');

  if (CONFIG.evm) {
    const listeners = {};
    const emit = (ev, data) => (listeners[ev] || []).slice().forEach((f) => { try { f(data); } catch (_) {} });
    const provider = {
      isAgentWallet: true,
      async request(args) {
        const { method, params } = args || {};
        const result = await send('evm', method, params);
        if (method === 'eth_requestAccounts') {
          emit('connect', { chainId: await send('evm', 'eth_chainId') });
          emit('accountsChanged', result);
        }
        if (method === 'wallet_switchEthereumChain' || method === 'wallet_addEthereumChain') {
          emit('chainChanged', await send('evm', 'eth_chainId'));
        }
        return result;
      },
      on(ev, f) { (listeners[ev] = listeners[ev] || []).push(f); return provider; },
      once(ev, f) { const g = (d) => { provider.removeListener(ev, g); f(d); }; return provider.on(ev, g); },
      removeListener(ev, f) { listeners[ev] = (listeners[ev] || []).filter((x) => x !== f); return provider; },
      off(ev, f) { return provider.removeListener(ev, f); },
      removeAllListeners(ev) { if (ev) delete listeners[ev]; else for (const k in listeners) delete listeners[k]; return provider; },
      enable() { return provider.request({ method: 'eth_requestAccounts' }); },
      isConnected() { return true; },
      sendAsync(payload, cb) {
        provider.request(payload).then((result) => cb(null, { id: payload.id, jsonrpc: '2.0', result }), (e) => cb(e));
      },
    };
    if (!('ethereum' in window)) {
      Object.defineProperty(window, 'ethereum', { value: provider, configurable: true });
    }
    // EIP-6963: let apps that list several wallets find this one.
    const detail = Object.freeze({
      info: Object.freeze({ uuid: CONFIG.uuid, name: 'Agent Wallet', icon: ICON, rdns: 'xyz.b4ai.agentwallet' }),
      provider,
    });
    const announce = () => window.dispatchEvent(new CustomEvent('eip6963:announceProvider', { detail }));
    window.addEventListener('eip6963:requestProvider', announce);
    announce();
  }

  if (CONFIG.solana) {
    const b64 = (u8) => btoa(String.fromCharCode(...u8));
    const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
    const chains = CONFIG.solana.chains;
    const features = ['solana:signTransaction', 'solana:signAndSendTransaction', 'solana:signMessage'];
    let accounts = [];
    const listeners = {};
    const changed = () => (listeners.change || []).slice().forEach((f) => { try { f({ accounts }); } catch (_) {} });
    const wallet = {
      version: '1.0.0',
      name: 'Agent Wallet',
      icon: ICON,
      chains,
      get accounts() { return accounts; },
      features: {
        'standard:connect': {
          version: '1.0.0',
          async connect(input) {
            if (!accounts.length && !(input && input.silent)) {
              const r = await send('solana', 'connect', {});
              accounts = [{ address: r.address, publicKey: unb64(r.publicKey), chains, features, label: 'Agent wallet' }];
              changed();
            }
            return { accounts };
          },
        },
        'standard:disconnect': {
          version: '1.0.0',
          async disconnect() { await send('solana', 'disconnect', {}); accounts = []; changed(); },
        },
        'standard:events': {
          version: '1.0.0',
          on(ev, f) {
            (listeners[ev] = listeners[ev] || []).push(f);
            return () => { listeners[ev] = (listeners[ev] || []).filter((x) => x !== f); };
          },
        },
        'solana:signTransaction': {
          version: '1.0.0',
          supportedTransactionVersions: ['legacy', 0],
          async signTransaction(...inputs) {
            const out = [];
            for (const i of inputs) {
              const r = await send('solana', 'signTransaction', { transaction: b64(i.transaction), chain: i.chain || chains[0] });
              out.push({ signedTransaction: unb64(r.signedTransaction) });
            }
            return out;
          },
        },
        'solana:signAndSendTransaction': {
          version: '1.0.0',
          supportedTransactionVersions: ['legacy', 0],
          async signAndSendTransaction(...inputs) {
            const out = [];
            for (const i of inputs) {
              const r = await send('solana', 'signAndSendTransaction', { transaction: b64(i.transaction), chain: i.chain || chains[0] });
              out.push({ signature: unb64(r.signature) });
            }
            return out;
          },
        },
        'solana:signMessage': {
          version: '1.0.0',
          async signMessage(...inputs) {
            const out = [];
            for (const i of inputs) {
              const r = await send('solana', 'signMessage', { message: b64(i.message) });
              out.push({ signedMessage: i.message, signature: unb64(r.signature) });
            }
            return out;
          },
        },
      },
    };
    // Wallet Standard registration, both ways round.
    const register = (api) => { try { api.register(wallet); } catch (_) {} };
    try { window.dispatchEvent(new CustomEvent('wallet-standard:register-wallet', { detail: register })); } catch (_) {}
    try { window.addEventListener('wallet-standard:app-ready', (e) => register(e.detail)); } catch (_) {}
  }
})();
