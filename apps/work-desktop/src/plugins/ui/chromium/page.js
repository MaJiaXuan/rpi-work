(function(origin) {
  'use strict';
  if (location.origin !== origin || window !== top || !document.body) return null;
  const entries = new Map();
  const url = location.href;
  function reference() {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    return Array.from(bytes, (b, i) => ([4, 6, 8, 10].includes(i) ? '-' : '') + b.toString(16).padStart(2, '0')).join('');
  }
  const visible = n => n.isConnected && n.getClientRects().length && n.checkVisibility({checkOpacity:true,checkVisibilityCSS:true}) && !n.closest('[hidden],[inert],[aria-hidden=true]');
  function describe(n) {
    if (!visible(n) || n.matches(':disabled,[readonly]') || n.closest('[aria-disabled=true]')) return;
    const type = n.type || n.localName;
    const label = String(n.getAttribute('aria-label') || n.labels?.[0]?.innerText || n.placeholder || n.getAttribute('data-placeholder') || (n.matches('a,button') ? n.innerText : '') || n.id).slice(0,128);
    if (/pass(word|code)|one.time|otp|captcha|cc-|密码|验证码|安全码|银行卡/i.test([type,label,n.autocomplete,n.name,n.id].join(' '))) return;
    if (n.form?.querySelector('input[type="password"],input[autocomplete=one-time-code]')) return;
    let role;
    if(n.matches('textarea') || n.matches('input') && ['text','email','tel','url','search','number'].includes(type) || (n.isContentEditable && !n.parentElement?.isContentEditable))role='textbox';
    if(n.matches('button[type=button]') || n.matches('a[href]') && /^https?:$/.test(n.protocol) && !n.download)role='button';
    if(!role || role==='button' && (!label || /submit|login|delete|send|pay|publish|authorize|confirm|登录|提交|删除|付款|支付|发布|发送|确认|授权|下单|转账/i.test(label+' '+n.innerText)))return;
    return {label,type,role,href:n.href};
  }
  // Only inspect the authorized document's own timing buffer. No request headers,
  // query strings, resource paths or response payloads leave this world.
  function networkErrors() {
    const errors = [];
    const entries = performance.getEntriesByType('resource');
    const types = ['fetch','xmlhttprequest','script','img','link','iframe','video','audio','css'];
    const record = (entry, type) => {
      if (entry.responseStatus >= 400 && entry.responseStatus < 600 && new URL(entry.name).origin === origin) {
        errors.push({type, status:entry.responseStatus, durationMs:Math.round(entry.duration)});
      }
    };
    const main = performance.getEntriesByType('navigation')[0];
    if (main) record(main, 'document');
    for (const item of entries.slice(-500)) {
      record(item, types.includes(item.initiatorType) ? item.initiatorType : 'other');
    }
    return {status:'observed', errors:errors.slice(-50), truncated:errors.length>50 || entries.length>500};
  }
  const frames = new Map();
  function readableFrame(node) {
    try {
      const child = node.contentDocument;
      if (!visible(node) || !child?.body || child.visibilityState !== 'visible' || child.location.origin !== origin) return null;
      if (!['http:', 'https:'].includes(child.location.protocol)) return null;
      return child;
    } catch { return null; }
  }
  function listFrames() {
    frames.clear();
    const result = [];
    for (const node of document.querySelectorAll('iframe')) {
      if (!visible(node)) continue;
      if (result.length === 32) return {status:'observed', frames:result, truncated:true};
      const child = readableFrame(node);
      if (!child) { result.push({readable:false}); continue; }
      const ref = reference();
      frames.set(ref, {node, child, url:child.location.href});
      result.push({readable:true, ref});
    }
    return {status:'observed', frames:result, truncated:false};
  }
  function readText(doc) {
    const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT);
    let text = '', count = 0;
    for (let t; (t = walker.nextNode()) && text.length < 12000 && count++ < 10000;) {
      const n = t.parentElement;
      if (!n || n.closest('input,textarea,select,script,style,[contenteditable],[role=textbox],iframe') || !visible(n)) continue;
      const value = t.data.trim();
      if (value) text += value.slice(0,12000) + '\n';
    }
    return {text:text.slice(0,12000), truncated:text.length>=12000 || count>10000};
  }
  return function(op,args){
    if(location.href!==url || document.visibilityState!=='visible')return {status:'stale_target'};
    if (op === 'network_errors') return networkErrors();
    if (op === 'frames') return listFrames();
    if (op === 'frame_text') {
      const target = frames.get(args.ref);
      if (!target || readableFrame(target.node) !== target.child || target.child.location.href !== target.url) {
        frames.delete(args.ref);
        return {status:'stale_frame'};
      }
      return {status:'observed', ...readText(target.child)};
    }
    if (op === 'route') {
      if (document.readyState !== 'complete') return {status:'loading'};
      const code = performance.getEntriesByType('navigation')[0]?.responseStatus;
      const challenges = 'input[type="password"],input[autocomplete=one-time-code],input[name*=captcha i],iframe[src*=captcha i],[data-sitekey]';
      const blocked = /^(sign in|log in|access denied|verify you are human|登录|请登录|安全验证|访问受限)/i;
      if (code >= 400 || blocked.test(document.title.trim()) ||
          Array.from(document.querySelectorAll(challenges)).some(visible)) return {status:'manual'};
    }
    if(op==='watch' || op==='route') {
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      let scanned = 0, count = 0;
      for (let node; (node = walker.nextNode()) && scanned < 64000 && count++ < 10000;) {
        const parent = node.parentElement;
        if (!parent || parent.closest('input,textarea,select,script,style,[contenteditable],[role=textbox],iframe') || !visible(parent)) continue;
        const value = node.data.slice(0, 64000 - scanned);
        if (value.includes(args.text)) return {status:'checked', matched:true};
        scanned += value.length;
      }
      return {status:'checked', matched:false};
    }
    if(op==='snapshot'){
      entries.clear();const elements=[];
      for(const n of document.querySelectorAll('input,textarea,button,a[href],[contenteditable]')){
        const d=describe(n);if(!d)continue;
        const ref=reference();entries.set(ref,{node:n,d});elements.push({ref,role:d.role,label:d.label});if(elements.length===100)break;
      }
      const {text, truncated} = readText(document);
      return {status:'observed',origin,elements,text,truncated:truncated || elements.length===100};
    }
    if(op==='scroll'){window.scrollBy(0,args.dy);return {status:'scrolled'}}
    const e=entries.get(args.ref), n=e?.node, d=n && describe(n);
    if(!d || JSON.stringify(d)!==JSON.stringify(e.d))return {status:'stale_element'};
    const r=n.getBoundingClientRect();if(!n.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)))return {status:'not_visible'};
    if(op==='click' && d.role==='button'){entries.clear();n.click();return {status:'dispatched'}}
    if(op==='fill' && d.role==='textbox' && typeof args.text==='string'){
      if(n.isContentEditable){if(n.innerText.trim())return {status:'manual_required'};n.textContent=args.text}
      else {if(n.maxLength>=0 && args.text.length>n.maxLength)return {status:'manual_required'};n.value=args.text}
      n.dispatchEvent(new Event('input',{bubbles:true}));n.dispatchEvent(new Event('change',{bubbles:true}));return {status:'filled'};
    }
    return {status:'manual_required'};
  }
})
