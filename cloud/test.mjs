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
let sent
await handle(new Request('https://localhost',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(row)}),{setJSON(){},get(){return 'mock'}},key,async(_,options)=>{sent=options.body;return {ok:true}})
assert.ok(sent.includes('0xc0000005')&&!sent.includes('Test'))
console.log('PASS auth, webhook validation, submit, status, list, crash, mock Discord')
}finally{server.close()}
