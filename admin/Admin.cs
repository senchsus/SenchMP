using System;
using System.IO;
using System.Net;
using System.Text;
using System.Linq;
using System.Drawing;
using System.Diagnostics;
using System.Windows.Forms;
using System.Web.Script.Serialization;
using System.Threading.Tasks;
using System.Security;

public class Report {
 public string id,date,nick,note,log,state,version,error;
 public override string ToString(){return date.Substring(5,11).Replace("T"," ")+"   "+state+"   "+(String.IsNullOrEmpty(nick)?"Гость":nick);}
}
public class Inbox { public Report[] rows; public bool discord; }
class Admin : Form {
 const string endpoint="https://senchmp-reports.netlify.app/reports";
 static readonly string keyPath=Path.Combine(AppDomain.CurrentDomain.BaseDirectory,"SenchMP.key");
 static string Call(string method,object data){
  try{return NativeCall(method,data);}
  catch(WebException e){
   if(e.Response!=null||!(e.Status==WebExceptionStatus.SecureChannelFailure||e.Status==WebExceptionStatus.ReceiveFailure||e.Status==WebExceptionStatus.SendFailure))throw;
   var node=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),"nodejs","node.exe");
   if(!File.Exists(node))throw;
   string script="let s='';process.stdin.on('data',d=>s+=d).on('end',async()=>{let q=JSON.parse(Buffer.from(s,'base64').toString());let r=await fetch('"+endpoint+"',{method:q.method,redirect:'error',signal:AbortSignal.timeout(20000),headers:{Authorization:'Bearer '+q.key,'Content-Type':'application/json'},body:q.data?JSON.stringify(q.data):undefined});if(!r.ok)process.exit(1);process.stdout.write(await r.text())})";
   var start=new ProcessStartInfo(node,"-e \""+script+"\""){UseShellExecute=false,CreateNoWindow=true,RedirectStandardInput=true,RedirectStandardOutput=true,StandardOutputEncoding=Encoding.UTF8};
   start.EnvironmentVariables.Remove("NODE_OPTIONS");
   using(var p=Process.Start(start)){
    var input=new JavaScriptSerializer().Serialize(new{method,data,key=File.ReadAllText(keyPath).Trim()});
    p.StandardInput.Write(Convert.ToBase64String(Encoding.UTF8.GetBytes(input)));p.StandardInput.Close();
    var result=p.StandardOutput.ReadToEnd();p.WaitForExit();
    if(p.ExitCode!=0)throw new IOException("Сервер отклонил запрос. Проверь ключ и данные.");
    return result;
   }
  }
 }
 static string NativeCall(string method,object data){
  var req=(HttpWebRequest)WebRequest.Create(endpoint);
  req.AllowAutoRedirect=false; req.Timeout=20000; req.Method=method;
  req.Headers["Authorization"]="Bearer "+File.ReadAllText(keyPath).Trim();
  if(data!=null){
   req.ContentType="application/json";
   var bytes=Encoding.UTF8.GetBytes(new JavaScriptSerializer().Serialize(data));
   using(var stream=req.GetRequestStream())stream.Write(bytes,0,bytes.Length);
  }
  using(var response=req.GetResponse())
  using(var reader=new StreamReader(response.GetResponseStream()))return reader.ReadToEnd();
 }
 static Inbox LoadData(){return new JavaScriptSerializer{MaxJsonLength=8000000}.Deserialize<Inbox>(Call("GET",null));}
 [STAThread] static int Main(string[] args){
  ServicePointManager.SecurityProtocol=SecurityProtocolType.Tls12;
  if(args.Contains("--check")){
   try{Console.WriteLine("Reports: "+LoadData().rows.Length);return 0;}
   catch(Exception e){Console.WriteLine(e.Message);return 1;}
  }
  Application.EnableVisualStyles(); Application.SetCompatibleTextRenderingDefault(false);
  Application.Run(new Admin());return 0;
 }
 Color panel=Color.FromArgb(30,37,48),mint=Color.FromArgb(99,229,191);
 Report[] rows=new Report[0];
 ListBox list=new ListBox();
 RichTextBox log=new RichTextBox();
 TextBox search=new TextBox(),hook=new TextBox();
 ComboBox filter=new ComboBox(),state=new ComboBox();
 Label status=new Label(),stats=new Label(),title=new Label(),discord=new Label();
 string[] states={"Новый","Изучается","Исправлен","Дубликат"};
 bool busy;
 Timer timer=new Timer{Interval=60000};
 T Put<T>(T c,int x,int y,int w,int h,string t) where T:Control{
  c.SetBounds(x,y,w,h);c.Text=t;c.ForeColor=ForeColor;c.BackColor=c is Label?BackColor:panel;
  Controls.Add(c);return c;
 }
 Button Btn(string t,int x,int y,int w,Action action){
  var b=Put(new Button(),x,y,w,36,t);b.FlatStyle=FlatStyle.Flat;b.FlatAppearance.BorderColor=Color.FromArgb(69,83,98);
  b.Click+=delegate{try{action();}catch(Exception e){status.Text=e.Message;}};return b;
 }
 Admin(){
  Text="SenchMP Admin";Font=new Font("Segoe UI",10);ClientSize=new Size(1090,710);StartPosition=FormStartPosition.CenterScreen;
  BackColor=Color.FromArgb(16,21,30);ForeColor=Color.WhiteSmoke;MaximizeBox=false;FormBorderStyle=FormBorderStyle.FixedSingle;
  Put(new Label(),24,18,320,44,"SenchMP   /   Admin").Font=new Font("Segoe UI",19,FontStyle.Bold);
  Put(stats,350,29,555,30,"").ForeColor=mint;Btn("Обновить",930,22,132,RefreshRows);
  Put(new Label(),24,76,320,23,"Поиск по отчётам и логам");
  Put(search,24,103,300,30,"");search.TextChanged+=delegate{Render();};
  Put(filter,24,141,300,31,"");filter.DropDownStyle=ComboBoxStyle.DropDownList;
  filter.Items.AddRange(new[]{"Все отчёты","Только краши","По версиям"});filter.Items.AddRange(states);filter.SelectedIndex=0;
  filter.SelectedIndexChanged+=delegate{Render();};
  Put(list,24,182,300,390,"");list.BorderStyle=BorderStyle.None;list.IntegralHeight=false;list.HorizontalScrollbar=true;
  list.SelectedIndexChanged+=delegate{ShowRow();};
  Put(title,350,78,712,26,"").ForeColor=mint;
  Put(log,350,107,712,408,"");log.ReadOnly=true;log.DetectUrls=false;log.BorderStyle=BorderStyle.None;log.Font=new Font("Consolas",10);
  Put(state,350,535,145,28,"");state.DropDownStyle=ComboBoxStyle.DropDownList;state.Items.AddRange(states);
  Btn("Сохранить",503,530,115,SaveState);
  Btn("Скачать лог",633,530,140,Export);
  Btn("Создать GitHub Issue ↗",790,530,272,Issue);
  Put(discord,24,594,300,26,"Discord • подключение");
  Put(hook,350,592,500,30,"");hook.UseSystemPasswordChar=true;
  Btn("Сохранить webhook",863,587,199,SaveHook);
  Put(status,24,648,1030,48,"Подключение…").ForeColor=mint;
  Shown+=delegate{RefreshRows();timer.Tick+=delegate{RefreshRows();};timer.Start();};
 }
 Report Selected{get{return list.SelectedItem as Report;}}
 void Render(){
  var prev=Selected;list.BeginUpdate();list.Items.Clear();
  var view=rows.Where(r=>(r.log+" "+r.nick+" "+r.note+" "+r.id).IndexOf(search.Text,StringComparison.OrdinalIgnoreCase)>=0);
  if(filter.SelectedIndex==1)view=view.Where(r=>r.error!="");
  if(filter.SelectedIndex>=3)view=view.Where(r=>r.state==filter.Text);
  foreach(var r in view)list.Items.Add(r);
  list.EndUpdate();
  if(list.Items.Count>0)list.SelectedIndex=Math.Max(0,list.Items.Cast<Report>().ToList().FindIndex(r=>prev!=null&&r.id==prev.id));
  ShowRow();
 }
 void ShowRow(){
  var r=Selected;
  title.Text="";log.Clear();state.SelectedIndex=-1;
  if(filter.SelectedIndex==2){
   title.Text="Статистика по версиям лаунчера";
   log.Text=String.Join("\n",list.Items.Cast<Report>().GroupBy(v=>v.version).Select(g=>g.Key+"    отчётов "+g.Count()+"    с ошибками "+g.Count(v=>v.error!="")));
   return;
  }
  if(r==null){title.Text="Нет отчётов";return;}
  title.Text=r.date.Replace("T"," ").Substring(0,19)+" UTC   /   "+r.version+"   /   "+(r.error==""?"Диагностика":r.error);
  state.SelectedItem=r.state;
  log.Text=r.id+"\n"+r.nick+"\n"+r.note+"\n\n"+r.log.Replace("Sample","\nSample");
  foreach(string term in new[]{r.error,search.Text}){
   if(String.IsNullOrWhiteSpace(term))continue;
   int i=log.Text.IndexOf(term,StringComparison.OrdinalIgnoreCase);
   if(i>=0){log.Select(i,term.Length);log.SelectionColor=Color.SandyBrown;}
  }
  log.Select(0,0);
 }
 async void RefreshRows(){
  if(busy)return;busy=true;
  try{
   var data=await Task.Run(()=>LoadData());rows=data.rows;
   stats.Text="Отчёты   "+rows.Length+"       Новые   "+rows.Count(r=>r.state==states[0])+"       С ошибками   "+rows.Count(r=>r.error!="");
   discord.Text=data.discord?"Discord • подключён":"Discord • вставь webhook справа";
   Render();status.Text="Синхронизация "+DateTime.Now.ToString("HH:mm:ss")+"   •   Последние 100 отчётов   •   Обновление каждую минуту";
  }catch(Exception e){status.Text=e.Message;}finally{busy=false;}
 }
 async void UpdateData(string method,object body){
  if(busy)return;busy=true;
  try{await Task.Run(()=>Call(method,body));hook.Clear();}
  catch(Exception e){status.Text=e.Message;busy=false;return;}
  busy=false;RefreshRows();
 }
 void SaveHook(){
  if(hook.Text.Length==0&&MessageBox.Show("Отключить Discord?","SenchMP",MessageBoxButtons.YesNo)!=DialogResult.Yes)return;
  UpdateData("PUT",new{url=hook.Text.Trim()});
 }
 void SaveState(){if(Selected!=null&&state.SelectedIndex>=0)UpdateData("PATCH",new{id=Selected.id,state=state.Text});}
 void Export(){
  if(Selected==null||filter.SelectedIndex==2)return;
  using(var d=new SaveFileDialog{FileName="SenchMP-"+Selected.id+".txt",Filter="Лог|*.txt"})
   if(d.ShowDialog()==DialogResult.OK)File.WriteAllText(d.FileName,log.Text,Encoding.UTF8);
 }
 void Issue(){
  var r=Selected;if(r==null||filter.SelectedIndex==2)return;
  var url="https://github.com/senchsus/SenchMP/issues/new?title="+Uri.EscapeDataString("SenchMP "+r.version+" "+r.error)+"&body="+Uri.EscapeDataString("Версия лаунчера "+r.version+"\n"+r.error+"\n\nШаги воспроизведения\n\nОжидаемый результат\n\nФактический результат");
  Process.Start(new ProcessStartInfo(url){UseShellExecute=true});
 }
}
