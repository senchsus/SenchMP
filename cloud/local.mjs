import {createServer} from 'node:http'
import {DatabaseSync} from 'node:sqlite'
import {handle} from './functions/reports.mjs'
import {readFileSync} from 'node:fs'
const db=new DatabaseSync(process.env.TEST_DB||process.env.LOCALAPPDATA+'/SenchMPAdmin/local.db')
db.exec('CREATE TABLE IF NOT EXISTS data(k TEXT PRIMARY KEY, v TEXT)')
const store={
 get:k=>JSON.parse(db.prepare('SELECT v FROM data WHERE k=?').get(k)?.v??'null'),
 setJSON:(k,v)=>db.prepare('INSERT OR REPLACE INTO data VALUES(?,?)').run(k,JSON.stringify(v)),
 list:()=>({blobs:db.prepare("SELECT k as key FROM data WHERE k LIKE 'r/%' ORDER BY k DESC LIMIT 100").all()})
}
export function local(key){
 return createServer(async(req,res)=>{
  try{
   if(req.url!='/reports'||req.headers.host!=='127.0.0.1:17864'||req.headers.origin){res.writeHead(403).end();return}
   let data=''
   req.setEncoding('utf8')
   for await(const part of req){data+=part;if(data.length>48000){res.writeHead(413).end();return}}
   const result=await handle(new Request('http://127.0.0.1:17864/reports',{method:req.method,headers:req.headers,body:data||undefined}),store,key)
   res.writeHead(result.status,Object.fromEntries(result.headers)).end(await result.text())
  }catch{res.writeHead(500).end()}
 }).listen(17864,'127.0.0.1')
}
if(!process.env.TEST_DB)local(readFileSync(process.env.LOCALAPPDATA+'/SenchMPAdmin/local.key','utf8').trim())
