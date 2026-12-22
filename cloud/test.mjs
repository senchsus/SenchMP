import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'
import {handle} from './functions/reports.mjs'
process.env.TEST_DB=':memory:'
const key=randomUUID(),server=(await import('./local.mjs')).local(key)
try{
const call=(method,body,admin=true)=>fetch('http://127.0.0.1:17864/reports',{method,headers:{'Content-Type':'application/json',Authorization:admin?'Bearer '+key:''},body:JSON.stringify(body)})
assert.equal((await call('GET',undefined,false)).status,401)
assert.equal((await call('PUT',{url:'https://example.com'})).status,400)
const row={log:'Sench MP Launcher 4.3.0\n0xc0000005 larp+0x26850ad',nick:'Test',note:'test'}
const {id}=await (await call('POST',row,false)).json()
assert.ok(id)
assert.equal((await call('PATCH',{id,state:'Изучается'},false)).status,401)
assert.equal((await call('PATCH',{id,state:'Изучается'})).status,200)
const {rows}=await (await call('GET')).json()
assert.equal(rows[0].version,'4.3.0')
assert.equal(rows[0].state,'Изучается')
assert.ok(rows[0].error)
assert.equal(rows[0].title,'Ошибка доступа к памяти')
const {describe,notification}=await import('./functions/reports.mjs')
const sample={...row,version:'4.3.1',id,log:row.log+'\nSample amb_err_max=16.8 amb_cars=22\nSample amb_err_max=41.4 amb_cars=0\nrtt 2.5ms'}
assert.ok(describe(sample).summary.includes('пик 41.4 м'))
assert.ok(describe(sample).summary.includes('0 → 22'))
assert.ok(!JSON.stringify(notification(sample)).includes('41.4'))
assert.equal(describe({log:''}).primary,'')
let sent
await handle(new Request('https://localhost',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(row)}),{setJSON(){},get(){return 'mock'}},key,async(_,options)=>{sent=options.body;return {ok:true}})
assert.ok(sent.includes('0xc0000005')&&!sent.includes('Test'))
const trace='t=1.000 player=1 snapshots=24 rtt_ms=3.2\nt=3.000 host=2'
assert.equal((await call('POST',{...row,trace:'t=0.000 password=123'},false)).status,400)
for(const discordTrace of [false,true]){
 const request=new Request('https://localhost',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({...row,log:'Sench MP Launcher 4.3.2\nMultiplayer',trace,discordTrace})})
 const res=await handle(request,{setJSON(k,v){assert.equal(v.trace,trace)},get(){return 'mock'}},key,async(_,options)=>{sent=options.body;return {ok:true}})
 assert.equal(res.status,201)
 if(discordTrace){
  const file=await sent.get('files[0]').text()
  assert.ok(file.includes(trace)&&!file.includes('Test'))
 }else assert.ok(!sent.includes('snapshots'))
}
console.log('PASS auth, webhook validation, submit, status, list, crash, mock Discord')
}finally{server.close()}
