import {randomUUID,timingSafeEqual} from 'node:crypto'
import {getStore} from '@netlify/blobs'
export const config={path:'/reports',rateLimit:{windowLimit:30,windowSize:60,aggregateBy:['ip']}}
const reply=(data,status=200)=>Response.json(data,{status,headers:{'Cache-Control':'no-store'}})
const states=['Новый','Изучается','Исправлен','Дубликат']
export async function handle(req,store,key,send=fetch){
 const admin=Buffer.from('Bearer '+key), auth=Buffer.from(req.headers.get('authorization')||'')
 if(!key||key.length<32)return reply({},503)
 if(req.method!=='POST' && !(admin.length===auth.length&&timingSafeEqual(admin,auth)))return reply({},401)
 const read=id=>store.get(id,{type:'json'})
 if(req.method==='GET'){
  const {blobs}=await store.list({prefix:'r/'})
  const ids=blobs.map(b=>b.key).sort().reverse().slice(0,100)
  const rows=[]
  for(let i=0;i<ids.length;i+=10)rows.push(...await Promise.all(ids.slice(i,i+10).map(read)))
  return reply({rows:rows.filter(Boolean),discord:!!await read('hook')})
 }
 if(!req.headers.get('content-type')?.startsWith('application/json'))return reply({},415)
 const raw=await req.text()
 if(raw.length>16000)return reply({},413)
 let b
 try{b=JSON.parse(raw)}catch{return reply({},400)}
 if(!b||typeof b!=='object')return reply({},400)
 if(req.method==='PUT'){
  if(typeof b.url!=='string'||(b.url&&!/^https:\/\/discord\.com\/api\/webhooks\/\d{15,22}\/[\w-]{40,150}$/.test(b.url)))return reply({},400)
  await store.setJSON('hook',b.url)
  return reply({ok:true})
 }
 if(req.method==='PATCH'){
  if(!states.includes(b.state)||typeof b.id!=='string'||!/^\d{13}-[a-f0-9-]{36}$/.test(b.id))return reply({},400)
  const row=await read('r/'+b.id)
  if(!row)return reply({},404)
  await store.setJSON('r/'+b.id,{...row,state:b.state})
  return reply({ok:true})
 }
 if(req.method!=='POST')return reply({},405)
 if(typeof b.log!=='string'||!/^Sench MP Launcher [\d.]{1,20}\n/.test(b.log)||b.log.length>9000||
 typeof b.note!=='string'||b.note.length>600||typeof b.nick!=='string'||b.nick.length>48)return reply({},400)
 const id=Date.now()+'-'+randomUUID()
 const row={id,date:new Date().toISOString(),nick:b.nick,note:b.note,log:b.log,state:states[0],
 version:b.log.split('\n')[0].slice(18),error:b.log.match(/0x[\da-f]{8} larp\+0x[\da-f]{1,16}/)?.[0]||''}
 await store.setJSON('r/'+id,row)
 try{
  const hook=await read('hook')
  if(hook){
   const result=await send(hook+'?wait=true',{method:'POST',redirect:'error',signal:AbortSignal.timeout(3500),
   headers:{'Content-Type':'application/json'},body:JSON.stringify({allowed_mentions:{parse:[]},
   content:'SenchMP • '+row.version+' • '+(row.error||'Отчёт')+' • '+id})})
   if(!result.ok)console.warn('Discord HTTP',result.status)
  }
 }catch{console.warn('Discord unavailable')}
 return reply({id},201)
}
export default req=>handle(req,getStore({name:'sench-reports',consistency:'strong'}),process.env.SENCH_ADMIN_KEY)
