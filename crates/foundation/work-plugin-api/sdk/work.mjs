// WorkrPi panel protocol 1. The host grants actions from component.json.
export function createClient(port) {
  const pending = new Map();
  const listeners = new Set();
  let sequence = 0;
  let closed = false;
  port.onmessage = ({data}) => {
    if (data?.type === 'hostState' || data?.type === 'theme') {
      for (const listener of listeners) listener(data);
      return;
    }
    if (data?.type !== 'result') return;
    const call = pending.get(data.id);
    if (!call) return;
    pending.delete(data.id);
    clearTimeout(call.timer);
    if (typeof data.error === 'string') call.reject(new Error(data.error));
    else call.resolve(data.value);
  };
  return Object.freeze({
    call(action, args = {}, timeout = 240000) {
      return new Promise((resolve, reject) => {
        if (closed) throw new Error('Panel closed');
        if (pending.size >= 8) throw new Error('Too many pending requests');
        const id = String(++sequence);
        const timer = setTimeout(() => {
          pending.delete(id);
          reject(new Error('Request timed out. Check the result before retrying.'));
        }, timeout);
        pending.set(id, {resolve, reject, timer});
        try { port.postMessage({type:'call', id, action, arguments:args}); }
        catch (error) { clearTimeout(timer); pending.delete(id); reject(error); }
      });
    },
    onEvent(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    close() {
      closed = true;
      for (const item of pending.values()) {
        clearTimeout(item.timer);
        item.reject(new Error('Panel closed'));
      }
      pending.clear();
      listeners.clear();
      port.close();
    }
  });
}

if (typeof window !== 'undefined' && window !== parent) {
  function connect(event) {
    if (event.source !== parent || event.data?.type !== 'rpi-component-init' ||
        event.data.protocol !== 1 || event.ports.length !== 1) return;
    window.removeEventListener('message', connect);
    const work = createClient(event.ports[0]);
    window.addEventListener('pagehide', () => work.close(), {once:true});
    window.dispatchEvent(new CustomEvent('work-ready', {detail:work}));
  }
  window.addEventListener('message', connect);
  parent.postMessage({type:'rpi-component-ready', protocol:1}, '*');
}
