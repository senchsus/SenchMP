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
 public string id,date,nick,note,log,state,version,error,title,summary,primary,trace;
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

 Color panel=Color.FromArgb(34,35,37),accent=Color.FromArgb(255,131,62),muted=Color.FromArgb(163,165,170),ink=Color.FromArgb(19,20,22);
 Report[] rows=new Report[0];
 ListBox list=new ListBox();
 RichTextBox log=new RichTextBox();
 TextBox search=new TextBox(),hook=new TextBox();
 class Picker:Button{
  public int SelectedIndex=-1;
  string[] values;
  public event EventHandler SelectedIndexChanged;
  public string SelectedItem {set{SelectIndex(Array.IndexOf(values,value));}}
  void SelectIndex(int i){SelectedIndex=i;Text=i<0?"—":values[i];if(SelectedIndexChanged!=null)SelectedIndexChanged(this,EventArgs.Empty);}
  public void Init(string[] options){
   values=options;FlatStyle=FlatStyle.Flat;FlatAppearance.BorderSize=0;Cursor=Cursors.Hand;TextAlign=ContentAlignment.MiddleLeft;Padding=new Padding(8,0,0,0);
   var menu=new ContextMenuStrip{ShowImageMargin=false,BackColor=BackColor,ForeColor=ForeColor,Font=Font};
   menu.Renderer=new ToolStripSystemRenderer();foreach(string item in options){var entry=menu.Items.Add(item);entry.Click+=delegate{SelectedItem=item;};}
   Click+=delegate{menu.MinimumSize=new Size(Width,0);menu.Show(this,0,Height);};
   SelectIndex(0);
  }
  protected override void OnPaint(PaintEventArgs e){
   base.OnPaint(e);using(var p=new Pen(ForeColor,1.5f)){int x=Width-19,y=Height/2-2;e.Graphics.DrawLines(p,new[]{new Point(x-4,y),new Point(x,y+4),new Point(x+4,y)});}
  }
 }
 Picker filter=new Picker(),state=new Picker();
 Label status=new Label(),stats=new Label(),title=new Label(),discord=new Label(),meta=new Label(),note=new Label(),count=new Label();
 Button[] actions;
 string[] states={"Новый","Изучается","Исправлен","Дубликат"};
 bool busy;
 Timer timer=new Timer{Interval=60000};
 [System.Runtime.InteropServices.DllImport("dwmapi.dll")]
 static extern int DwmSetWindowAttribute(IntPtr h,int attr,ref int value,int size);
 protected override void OnHandleCreated(EventArgs e){
  base.OnHandleCreated(e);int dark=1;DwmSetWindowAttribute(Handle,20,ref dark,4);
 }
 T Put<T>(T c,int x,int y,int w,int h,string t) where T:Control{
  c.Text=t;c.ForeColor=ForeColor;c.BackColor=c is Label?BackColor:panel;
  c.SetBounds(x,y,w,h);Controls.Add(c);return c;
 }
 Label LabelAt(Label l,string t,int x,int y,int w,int h,float size,Color color,bool bold=false){
  Put(l,x,y,w,h,t);l.Font=new Font(bold?"Segoe UI Semibold":"Segoe UI",size);l.ForeColor=color;
  l.TextAlign=ContentAlignment.MiddleLeft;l.AutoEllipsis=true;l.UseMnemonic=false;return l;
 }
 Button Btn(string t,int x,int y,int w,Action action,bool primary=false){
  var b=Put(new Button(),x,y,w,38,t);b.FlatStyle=FlatStyle.Flat;b.FlatAppearance.BorderSize=0;
  b.Font=new Font("Segoe UI Semibold",10);b.Cursor=Cursors.Hand;
  if(primary){b.BackColor=accent;b.ForeColor=ink;}
  b.Click+=delegate{try{action();}catch(Exception e){status.Text=e.Message;}};return b;
 }
 protected override void OnPaint(PaintEventArgs e){
  base.OnPaint(e);var g=e.Graphics;
  using(var pen=new Pen(Color.FromArgb(48,49,52))){
   g.DrawLine(pen,0,72,1120,72);g.DrawLine(pen,352,72,352,636);g.DrawLine(pen,0,636,1120,636);
   g.DrawLine(pen,380,227,1090,227);
  }
  g.SmoothingMode=System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
  using(var brush=new SolidBrush(accent)){
   for(int i=0;i<3;i++){int x=24+i*12;g.FillPolygon(brush,new[]{new Point(x,50),new Point(x+10,22),new Point(x+19,22),new Point(x+9,50)});}
  }
  using(var bg=new SolidBrush(panel)){g.FillRectangle(bg,22,139,308,36);}
  using(var bg=new SolidBrush(ink)){g.FillRectangle(bg,380,280,710,275);}
 }
 void DrawRow(object sender,DrawItemEventArgs e){
  if(e.Index<0||e.Index>=list.Items.Count)return;
  var r=(Report)list.Items[e.Index];var g=e.Graphics;var rect=e.Bounds;
  bool active=(e.State&DrawItemState.Selected)!=0;
  using(var bg=new SolidBrush(active?Color.FromArgb(47,43,40):BackColor))g.FillRectangle(bg,rect);
  int y=rect.Top,w=rect.Width;
  using(var br=new SolidBrush(accent))if(active)g.FillRectangle(br,0,y,3,rect.Height-1);
  var flags=TextFormatFlags.NoPrefix|TextFormatFlags.SingleLine|TextFormatFlags.EndEllipsis|TextFormatFlags.VerticalCenter;
  using(var f=new Font("Segoe UI Semibold",11))
  using(var small=new Font("Segoe UI",9)){
   TextRenderer.DrawText(g,String.IsNullOrWhiteSpace(r.nick)?"Гость":r.nick,f,new Rectangle(12,y+7,w-120,24),ForeColor,flags);
   TextRenderer.DrawText(g,r.state,small,new Rectangle(w-106,y+7,93,24),r.state==states[2]?Color.FromArgb(119,204,163):accent,flags|TextFormatFlags.Right);
   TextRenderer.DrawText(g,r.date.Substring(5,11).Replace("T"," ")+"     /     v"+r.version+"     /     "+(r.error==""?"Отчёт":"Краш"),small,new Rectangle(12,y+32,w-19,22),muted,flags);
  }
  using(var pen=new Pen(panel))g.DrawLine(pen,0,y+63,w,y+63);
 }
 void HookDialog(){
  using(var d=new Form()){
   d.Text="Discord";d.BackColor=BackColor;d.ForeColor=ForeColor;d.Font=Font;d.ClientSize=new Size(500,180);
   d.StartPosition=FormStartPosition.CenterParent;d.FormBorderStyle=FormBorderStyle.FixedDialog;d.MinimizeBox=d.MaximizeBox=false;
   d.Controls.Add(new Label{Text=discord.Text+"\nВставь адрес вебхука закрытого канала.",Bounds=new Rectangle(20,15,460,49)});
   hook=new TextBox{UseSystemPasswordChar=true,BackColor=panel,ForeColor=ForeColor,Bounds=new Rectangle(20,72,460,30)};
   d.Controls.Add(hook);
   var save=new Button{Text="Сохранить",DialogResult=DialogResult.OK,FlatStyle=FlatStyle.Flat,ForeColor=ink,BackColor=accent,Bounds=new Rectangle(336,118,144,36)};
   var off=new Button{Text="Отключить",DialogResult=DialogResult.No,FlatStyle=FlatStyle.Flat,Bounds=new Rectangle(20,118,125,36)};
   d.Controls.Add(save);d.Controls.Add(off);var result=d.ShowDialog(this);
   if(result==DialogResult.No){hook.Clear();SaveHook();}
   if(result==DialogResult.OK&&!String.IsNullOrWhiteSpace(hook.Text))SaveHook();
  }
 }
 Admin(){
  Text="SenchMP Admin";ShowIcon=false;Font=new Font("Segoe UI",10);ClientSize=new Size(1120,680);StartPosition=FormStartPosition.CenterScreen;
  BackColor=Color.FromArgb(25,26,28);ForeColor=Color.FromArgb(241,241,239);MaximizeBox=false;FormBorderStyle=FormBorderStyle.FixedSingle;DoubleBuffered=true;
  LabelAt(new Label(),"SenchMP",78,10,140,50,21,ForeColor,true);
  LabelAt(new Label(),"ADMIN",217,16,75,43,10,accent,true);
  LabelAt(stats,"",380,14,452,42,10,muted);
  Btn("Discord",844,17,112,HookDialog);Btn("↻   Обновить",968,17,122,RefreshRows);
  LabelAt(new Label(),"Отчёты",22,84,170,43,17,ForeColor,true);
  LabelAt(count,"",264,89,66,33,11,muted).TextAlign=ContentAlignment.MiddleRight;
  Put(search,34,146,284,24,"");search.BorderStyle=BorderStyle.None;search.TextChanged+=delegate{Render();};
  Put(filter,22,185,308,34,"");filter.Init(new[]{"Все статусы","Только краши","По версиям"}.Concat(states).ToArray());
  filter.SelectedIndexChanged+=delegate{Render();};
  Put(list,22,227,308,395,"");list.BorderStyle=BorderStyle.None;list.BackColor=BackColor;list.IntegralHeight=false;list.DrawMode=DrawMode.OwnerDrawFixed;list.ItemHeight=64;list.DrawItem+=DrawRow;
  list.SelectedIndexChanged+=delegate{ShowRow();};
  LabelAt(title,"",380,85,710,46,19,ForeColor,true);
  LabelAt(meta,"",381,128,710,26,10,muted);
  LabelAt(note,"",381,160,710,60,11,ForeColor);
  LabelAt(new Label(),"Журнал диагностики",380,235,345,38,12,ForeColor,true);
  Btn("Скачать лог ↓",948,235,142,Export).BackColor=BackColor;
  Put(log,396,294,678,246,"");log.BackColor=ink;log.ForeColor=Color.FromArgb(205,211,214);log.ReadOnly=true;log.DetectUrls=false;log.BorderStyle=BorderStyle.None;log.Font=new Font("Consolas",10.5f);
  Put(state,380,575,158,38,"");state.Init(states);
  actions=new[]{Btn("Сохранить",550,575,124,SaveState),Btn("Создать GitHub Issue  ↗",851,575,239,Issue,true)};
  LabelAt(discord,"Discord",22,640,305,34,9,muted);
  LabelAt(status,"Подключение…",380,640,715,34,9,muted);
  Shown+=delegate{SendMessage(search.Handle,0x1501,IntPtr.Zero,"Поиск по нику, коду или логу");RefreshRows();timer.Tick+=delegate{RefreshRows();};timer.Start();};
 }
 [System.Runtime.InteropServices.DllImport("user32.dll",CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
 static extern IntPtr SendMessage(IntPtr hwnd,int msg,IntPtr wParam,string lParam);
 Report Selected{get{return list.SelectedItem as Report;}}
 void Render(){
  var prev=Selected;list.BeginUpdate();list.Items.Clear();
  var view=rows.Where(r=>(r.summary+" "+r.title+" "+r.log+" "+r.nick+" "+r.note+" "+r.id).IndexOf(search.Text,StringComparison.OrdinalIgnoreCase)>=0);
  if(filter.SelectedIndex==1)view=view.Where(r=>r.error!="");
  if(filter.SelectedIndex>=3)view=view.Where(r=>r.state==filter.Text);
  foreach(var r in view)list.Items.Add(r);
  count.Text=list.Items.Count.ToString();list.EndUpdate();
  if(list.Items.Count>0)list.SelectedIndex=Math.Max(0,list.Items.Cast<Report>().ToList().FindIndex(r=>prev!=null&&r.id==prev.id));
  ShowRow();
 }
 void ShowRow(){
  var r=Selected;
  title.Text=meta.Text=note.Text="";log.Clear();state.SelectedItem=null;
  bool enabled=r!=null&&filter.SelectedIndex!=2;state.Enabled=enabled;foreach(var b in actions)b.Enabled=enabled;
  if(filter.SelectedIndex==2){
   title.Text="Статистика по версиям лаунчера";
   log.Text=String.Join("\n",list.Items.Cast<Report>().GroupBy(v=>v.version).Select(g=>g.Key+"    отчётов "+g.Count()+"    с ошибками "+g.Count(v=>v.error!="")));
   return;
  }
  if(r==null){title.Text="Нет отчётов";note.Text="Проверь фильтр или дождись нового отчёта.";return;}
  title.Text=(String.IsNullOrWhiteSpace(r.nick)?"Гость":r.nick)+"  /  "+(r.title??"Диагностика");
  meta.Text=r.date.Replace("T"," ").Substring(0,19)+" UTC     ·     Лаунчер "+r.version+"     ·     #"+r.id.Substring(r.id.Length-8);
  note.Text=String.IsNullOrWhiteSpace(r.note)?"Комментария нет":r.note;
  state.SelectedItem=r.state;
  log.Text=(r.note.Length>75||r.note.Contains("\n")?r.note+"\n\n":"")+ReportFile(r);
  foreach(string term in new[]{r.error,search.Text}){
   if(String.IsNullOrWhiteSpace(term))continue;
   int i=log.Text.IndexOf(term,StringComparison.OrdinalIgnoreCase);
   if(i>=0){log.Select(i,term.Length);log.SelectionColor=Color.SandyBrown;}
  }
  log.Select(0,0);log.ScrollToCaret();
 }
 async void RefreshRows(){
  if(busy)return;busy=true;
  try{
   var data=await Task.Run(()=>LoadData());
   bool changed=rows.Length==0||!rows.Select(r=>r.id+r.state).SequenceEqual(data.rows.Select(r=>r.id+r.state));rows=data.rows;
   stats.Text="Отчёты   "+rows.Length+"       Новые   "+rows.Count(r=>r.state==states[0])+"       С ошибками   "+rows.Count(r=>r.error!="");
   discord.Text=data.discord?"Discord • подключён":"Discord   /   не подключён";
   if(changed)Render();status.Text="Синхронизация "+DateTime.Now.ToString("HH:mm:ss")+"   •   Последние 100 отчётов   •   Обновление каждую минуту";
  }catch(Exception e){status.Text=e.Message;}finally{busy=false;}
 }
 async void UpdateData(string method,object body){
  if(busy){status.Text="Дождись завершения синхронизации и повтори.";return;}busy=true;
  try{await Task.Run(()=>Call(method,body));if(!hook.IsDisposed)hook.Clear();}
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
   if(d.ShowDialog()==DialogResult.OK)File.WriteAllText(d.FileName,ReportFile(Selected),Encoding.UTF8);
 }
 static string ReportFile(Report r){
  return r.summary+"\n\n—— Мультиплеер ——\n"+
    (String.IsNullOrEmpty(r.trace)?"Расширенный журнал не приложен. Ниже сохранённая сводка.":"Время t в секундах, пинг в мс. Счётчики накопительные.\n"+r.trace)+
    "\n\n—— Сводка лаунчера ——\n"+r.log;
 }
 static string IssueText(Report r){
  var lines=(r.summary??r.error).Split('\n');
  var text=lines.Length>1?String.Join("\n",lines.Skip(1)):lines[0];
  return ("SenchMP "+r.version+" · #"+r.id.Substring(r.id.Length-8)+" · "+r.date.Substring(0,16).Replace("T"," ")+" UTC\n\n"+r.title+"\n"+text.Replace("Ошибки VODKA и замеры мода могут относиться к разным запускам.","Возможны разные сеансы.")).Replace("\n","\r\n");
 }
 void Issue(){
  var r=Selected;if(r==null||filter.SelectedIndex==2)return;
  using(var d=new Form()){
   d.Text="Новая задача";d.BackColor=BackColor;d.ForeColor=ForeColor;d.Font=Font;
   d.ClientSize=new Size(650,520);d.StartPosition=FormStartPosition.CenterParent;d.FormBorderStyle=FormBorderStyle.FixedDialog;d.MaximizeBox=d.MinimizeBox=false;
   var name=new TextBox{Text=("["+r.version+"] "+r.title+" "+r.primary).Trim(),Bounds=new Rectangle(20,20,610,32),BackColor=panel,ForeColor=ForeColor,MaxLength=110};
   var body=new TextBox{Multiline=true,AcceptsReturn=true,ScrollBars=ScrollBars.Vertical,Text=IssueText(r),Bounds=new Rectangle(20,62,610,260),BackColor=panel,ForeColor=ForeColor};
   var info=new Label{Text="Проверяю GitHub…",Bounds=new Rectangle(20,373,610,65)};
   var copy=new Button{Text="Копировать",Bounds=new Rectangle(20,450,130,42),FlatStyle=FlatStyle.Flat};
   var save=new Button{Text="Сохранить .md",Bounds=new Rectangle(162,450,162,42),FlatStyle=FlatStyle.Flat};
   var open=new Button{Text="Открыть в GitHub",Bounds=new Rectangle(365,450,265,42),FlatStyle=FlatStyle.Flat,Enabled=false,BackColor=accent,ForeColor=ink};
   var comment=new Button{Text="Добавить комментарий игрока",Bounds=new Rectangle(20,330,300,35),FlatStyle=FlatStyle.Flat,Enabled=!String.IsNullOrWhiteSpace(r.note)};
   comment.Click+=delegate{
    body.AppendText("\r\n\r\nКомментарий игрока\r\n"+r.note);comment.Enabled=false;
   };
   var attach=new Button{Text="Сохранить лог для GitHub",Bounds=new Rectangle(330,330,300,35),FlatStyle=FlatStyle.Flat};
   attach.Click+=delegate{
    using(var file=new SaveFileDialog{FileName="SenchMP-"+r.id.Substring(r.id.Length-8)+".txt",Filter="Журнал|*.txt"})
     if(file.ShowDialog(d)==DialogResult.OK)try{
      File.WriteAllText(file.FileName,ReportFile(r),Encoding.UTF8);
      info.Text="Проверь файл перед публикацией. Перетащи его в описание задачи на GitHub.";
      Process.Start("explorer.exe","/select,\""+file.FileName+"\"");
     }catch(Exception ex){info.Text=ex.Message;}
   };
   d.Controls.AddRange(new Control[]{name,body,info,copy,save,open,comment,attach});
   Func<string> draft=()=>"# "+name.Text+"\r\n\r\n"+body.Text;
   copy.Click+=delegate{try{Clipboard.SetText(draft());copy.Text="Скопировано";}catch(Exception ex){info.Text=ex.Message;}};
   save.Click+=delegate{
    using(var file=new SaveFileDialog{FileName="SenchMP-"+r.id+".md",Filter="Markdown|*.md"})
     if(file.ShowDialog(d)==DialogResult.OK)try{File.WriteAllText(file.FileName,draft(),Encoding.UTF8);}catch(Exception ex){info.Text=ex.Message;}
   };
   d.Shown+=async delegate{
    try{
     var enabled=await Task.Run(()=>{
      using(var client=new WebClient()){
       client.Headers[HttpRequestHeader.UserAgent]="SenchMP-Admin";
       var data=new JavaScriptSerializer().Deserialize<System.Collections.Generic.Dictionary<string,object>>(client.DownloadString("https://api.github.com/repos/senchsus/SenchMP"));
       return (bool)data["has_issues"];
      }
     });
     if(d.IsDisposed)return;
     open.Enabled=enabled;
     info.Text=enabled?"Задача будет публичной после подтверждения на GitHub. Проверь текст перед публикацией.":"В senchsus/SenchMP отключены Issues. Сохрани задачу на ПК или скопируй текст.";
    }catch{if(!d.IsDisposed){open.Enabled=true;info.Text="GitHub не ответил на проверку. Перед публикацией проверь текст публичной задачи.";}}
   };
   open.Click+=delegate{
    try{
     string url="https://github.com/senchsus/SenchMP/issues/new?title="+Uri.EscapeDataString(name.Text)+"&body="+Uri.EscapeDataString(body.Text);
     if(url.Length>2000){
      if(MessageBox.Show(d,"Текст длиннее лимита ссылки. Скопировать его в буфер и открыть GitHub с заголовком? Вставь описание через Ctrl+V.","Создание задачи",MessageBoxButtons.YesNo)!=DialogResult.Yes)return;
      Clipboard.SetText(body.Text);
      url="https://github.com/senchsus/SenchMP/issues/new?title="+Uri.EscapeDataString(name.Text);
     }
     Process.Start(new ProcessStartInfo(url){UseShellExecute=true});
    }catch(Exception ex){info.Text=ex.Message;}
   };
   d.ShowDialog(this);
  }
 }
}
