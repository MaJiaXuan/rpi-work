import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createClient} from './work.mjs';
test('requests correlate out of order, events unsubscribe and close rejects',async()=>{
  const sent=[];
  const port={postMessage:message=>sent.push(message),close(){}};
  const client=createClient(port);
  const a=client.call('status');
  const b=client.call('diff',{path:'one'});
  assert.deepEqual(sent[0],{type:'call',id:'1',action:'status',arguments:{}});
  port.onmessage({data:{type:'result',id:'2',error:'denied'}});
  port.onmessage({data:{type:'result',id:'1',value:'ok'}});
  await assert.rejects(b,/denied/);
  assert.equal(await a,'ok');
  const events=[];
  const stop=client.onEvent(data=>events.push(data));
  port.onmessage({data:{type:'hostState',field:'tools'}});
  stop();
  port.onmessage({data:{type:'theme'}});
  assert.equal(events.length,1);
  await assert.rejects(client.call('slow',{},1),/timed out/);
  const pending = client.call('read');
  client.close();
  await assert.rejects(pending,/closed/);
});

test('late responses cannot complete newer calls and queue pressure is bounded', async () => {
  const sent = [];
  const port = {postMessage: message => sent.push(message), close() {}};
  const client = createClient(port);
  await assert.rejects(client.call('read', {}, 1), /timed out/);
  const calls = Array.from({length:8}, () => client.call('status'));
  await assert.rejects(client.call('status'), /Too many/);
  port.onmessage({data:{type:'result', id:sent[0].id, value:'stale'}});
  for (const {id} of sent.slice(1)) port.onmessage({data:{type:'result', id, value:id}});
  assert.deepEqual(await Promise.all(calls), sent.slice(1).map(message => message.id));
  client.close();
  await assert.rejects(client.call('status'), /closed/);
});
