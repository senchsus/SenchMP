import {randomUUID,timingSafeEqual} from 'node:crypto'
import {getStore} from '@netlify/blobs'
export const config={path:'/reports',rateLimit:{windowLimit:30,windowSize:60,aggregateBy:['ip']}}
const reply=(data,status=200)=>Response.json(data,{status,headers:{'Cache-Control':'no-store'}})
const states=['Новый','Изучается','Исправлен','Дубликат']
const keys=new Set('player sent snapshots rtt_ms host ticks bodies created removed cars seated seat_attempts exits car_warps car_err_max passenger_no_seat amb_cars amb_peds amb_drivers amb_warps amb_err_max replica_repairs shots_sent shots_played hits_taken hits_ignored damage_taken deaths respawns dropped refused'.split(' '))
export function validTrace(trace){
 if(typeof trace!=='string'||trace.length>30000)return false
 if(!trace)return true
 const lines=trace.split('\n')
 return lines.length<=160&&lines.every(line=>{
  const [stamp,...pairs]=line.split(' ')
  return /^t=\d{1,10}\.\d{3}$/.test(stamp)&&pairs.length>0&&pairs.length<=keys.size&&pairs.every(pair=>{
   const m=/^([a-z_]+)=(\d{1,18}(?:\.\d{1,16})?)$/.exec(pair)
   return m&&keys.has(m[1])
  })
 })
}
function discordBody(row,attach){
 const message=notification(row)
 if(!attach||!row.trace)return {headers:{'Content-Type':'application/json'},body:JSON.stringify(message)}
 const filename='SenchMP-'+row.id.slice(-8)+'.txt'
 const form=new FormData()
 message.attachments=[{id:0,filename,description:'Журнал мультиплеера SenchMP'}]
 form.append('payload_json',JSON.stringify(message))
 form.append('files[0]',new Blob(['SenchMP '+row.version+'\nВремя t в секундах от запуска мода. RTT в мс. Счётчики накопительные.\n\n'+row.trace],{type:'text/plain'}),filename)
 return {body:form}
}
const explanations={
 '0xc0000005':['Ошибка доступа к памяти','Игра попыталась обратиться к недоступной области памяти. Код не указывает, какой мод или компонент вызвал сбой.'],
 '0x80000003':['Точка останова','Игра остановила выполнение. Это может быть реакция на более раннюю ошибку.'],
 '0xc000001d':['Недопустимая инструкция','Процессор не смог выполнить инструкцию игры.'],
 '0xc00000fd':['Переполнение стека','Потоку игры не хватило места в стеке вызовов.']
}
export function describe(row){
 const errors=[...new Set(row.log.match(/0x[\da-f]{8} larp\+0x[\da-f]{1,16}\b/gi)||[])].slice(-3)
 const primary=errors.find(e=>!e.startsWith('0x80000003'))||errors[0]||''
 const [title,detail]=explanations[primary.slice(0,10).toLowerCase()]||(primary?
  ['Исключение в журнале игры','Для определения причины нужен контекст сбоя.']:
  ['Диагностика SenchMP','В доступном фрагменте журнала нет кода исключения.'])
 const samples=row.log.split('\n').filter(l=>l.startsWith('Sample ')).slice(0,8).reverse()
 const metrics=[]
 const ping=row.log.match(/^rtt (\d{1,6}(?:\.\d{1,3})?)ms$/m)
 if(ping)metrics.push('Пинг: '+ping[1]+' мс')
 for(const [key,label] of Object.entries({amb_cars:'Машины',amb_peds:'Пешеходы',amb_drivers:'Водители',amb_err_max:'Расхождение позиций',amb_warps:'Телепортации транспорта',hits_ignored:'Пропущенные попадания',replica_repairs:'Коррекции копий'})){
  const values=samples.map(line=>line.split(' ').find(s=>s.startsWith(key+'='))?.split('=')[1]).filter(v=>/^\d{1,10}(\.\d{1,4})?$/.test(v)).map(Number)
  if(!values.length)continue
  const first=values[0],last=values.at(-1),peak=Math.max(...values)
  metrics.push(label+': '+(first===last?last:first+' → '+last)+(key==='amb_err_max'?' м, пик '+peak+' м':''))
 }
 const summary=[detail,...errors.map(e=>e.replace(' larp+',' · larp+')),metrics.length?'Замеры SenchMP ('+samples.length+'), от старых к новым':'',...metrics,'Ошибки VODKA и замеры мода могут относиться к разным запускам.'].filter(Boolean).join('\n')
 return {title,detail,primary,summary}
}
export function notification(row){
 const {title,detail,primary}=describe(row)
 const fields=[{name:'Лаунчер',value:row.version,inline:true},{name:'Поиск в SenchMP Admin',value:row.id.slice(-8),inline:true}]
 if(primary)fields.push({name:'Запись VODKA',value:primary.replace(' larp+',' · модуль larp, смещение +')})
 return {allowed_mentions:{parse:[]},embeds:[{title,description:detail,color:primary?0xf17c39:0x42ae90,fields,footer:{text:'SenchMP  /  Код мог остаться от предыдущего запуска'}}]}
}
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
  return reply({rows:rows.filter(Boolean).map(row=>({...row,...describe(row)})),discord:!!await read('hook')})
 }
 if(!req.headers.get('content-type')?.startsWith('application/json'))return reply({},415)
 const raw=await req.text()
 if(raw.length>48000)return reply({},413)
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
 if(!validTrace(b.trace??''))return reply({},400)
 if(typeof b.log!=='string'||!/^Sench MP Launcher [\d.]{1,20}\n/.test(b.log)||b.log.length>9000||
 typeof b.note!=='string'||b.note.length>600||typeof b.nick!=='string'||b.nick.length>48)return reply({},400)
 const id=Date.now()+'-'+randomUUID()
 const row={id,date:new Date().toISOString(),nick:b.nick,note:b.note,log:b.log,trace:b.trace??'',state:states[0],
 version:b.log.split('\n')[0].slice(18),error:b.log.match(/0x[\da-f]{8} larp\+0x[\da-f]{1,16}/)?.[0]||''}
 await store.setJSON('r/'+id,row)
 try{
  const hook=await read('hook')
  if(hook){
   const result=await send(hook+'?wait=true',{method:'POST',redirect:'error',signal:AbortSignal.timeout(3500),
   ...discordBody(row,b.discordTrace===true)})
   if(!result.ok)console.warn('Discord HTTP',result.status)
  }
 }catch{console.warn('Discord unavailable')}
 return reply({id},201)
}
export default req=>handle(req,getStore({name:'sench-reports',consistency:'strong'}),process.env.SENCH_ADMIN_KEY)
