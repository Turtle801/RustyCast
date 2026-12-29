using System;
using System.IO;
using System.Drawing;
using System.Diagnostics;
using System.Windows.Forms;
using System.Reflection;
using System.Security.Cryptography;
using Microsoft.Win32;

[assembly: AssemblyTitle("Installation de RustyCast")]
[assembly: AssemblyProduct("RustyCast")]
[assembly: AssemblyVersion("@VERSION@.0")]

static class Setup {
    const string Version = "@VERSION@";
    const string Apk = "RustyCast-@CODE@.apk";
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\RustyCast";
    static string At(Environment.SpecialFolder f) { return Environment.GetFolderPath(f); }
    static readonly string Root = Path.Combine(At(Environment.SpecialFolder.LocalApplicationData), "Programs", "RustyCast");
    static readonly string Exe = Path.Combine(Root, "RustyCast.exe");
    static readonly string Maintenance = Path.Combine(Root, "Maintenance.exe");
    static readonly string Menu = Path.Combine(At(Environment.SpecialFolder.Programs), "RustyCast.lnk");
    static readonly string Desktop = Path.Combine(At(Environment.SpecialFolder.DesktopDirectory), "RustyCast.lnk");
    static readonly string Store = Path.Combine(At(Environment.SpecialFolder.UserProfile), ".rustycast", "apk");
    static byte[] Resource(string name) {
        using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream(name))
        using (var data = new MemoryStream()) {
            if (stream == null) throw new Exception("Fichier absent : " + name);
            stream.CopyTo(data);
            return data.ToArray();
        }
    }
    static string Hash(byte[] bytes) {
        using (var sha = SHA256.Create()) return BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-","");
    }
    static void Write(string file, byte[] bytes) {
        string part = file + "." + Guid.NewGuid().ToString("N") + ".tmp";
        File.WriteAllBytes(part,bytes);
        if (File.Exists(file)) File.Replace(part,file,null);
        else File.Move(part,file);
    }
    static void Shortcut(string file, bool remove) {
        dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        dynamic link = shell.CreateShortcut(file);
        if (remove) {
            if (File.Exists(file) && String.Equals((string)link.TargetPath,Exe,StringComparison.OrdinalIgnoreCase)) File.Delete(file);
            return;
        }
        if (File.Exists(file) && !String.Equals((string)link.TargetPath,Exe,StringComparison.OrdinalIgnoreCase)) return;
        link.TargetPath=Exe; link.WorkingDirectory=Root; link.IconLocation=Exe+",0"; link.Save();
    }
    static void CheckClosed() {
        if (Process.GetProcessesByName("RustyCast").Length>0)
            throw new Exception("RustyCast est ouvert. Quitte-le après ta diffusion, puis réessaie.");
    }
    static void Install(bool desktop) {
        CheckClosed();
        Directory.CreateDirectory(Root);
        if (File.Exists(Exe) && !File.Exists(Maintenance))
            throw new Exception("Un autre fichier RustyCast.exe existe déjà dans " + Root);
        Write(Exe, Resource("RustyCast.exe"));
        if (!String.Equals(Application.ExecutablePath,Maintenance,StringComparison.OrdinalIgnoreCase))
            Write(Maintenance,File.ReadAllBytes(Application.ExecutablePath));
        Directory.CreateDirectory(Store);
        string info=Path.Combine(Store,"version.json");
        var serializer=new System.Web.Script.Serialization.JavaScriptSerializer();
        if (!File.Exists(info) || Convert.ToInt32(serializer.Deserialize<System.Collections.Generic.Dictionary<string,object>>(File.ReadAllText(info))["version_code"])<=@CODE@) {
            Write(Path.Combine(Store,Apk),Resource(Apk));
            Write(info,Resource("version.json"));
        }
        using (var reg=Registry.CurrentUser.CreateSubKey(Key)) {
            reg.SetValue("DisplayName","RustyCast");
            reg.SetValue("DisplayVersion",Version);
            reg.SetValue("DisplayIcon",Exe);
            reg.SetValue("InstallLocation",Root);
            reg.SetValue("UninstallString","\""+Maintenance+"\" --uninstall");
            reg.SetValue("NoModify",1); reg.SetValue("NoRepair",1);
        }
        Shortcut(Menu,false);
        if(desktop) Shortcut(Desktop,false);
    }
    static void Remove() {
        CheckClosed();
        if (!File.Exists(Maintenance) || Registry.CurrentUser.OpenSubKey(Key)==null) return;
        if(MessageBox.Show("Désinstaller RustyCast ? Les réglages, les associations et les pilotes seront conservés.","RustyCast",MessageBoxButtons.YesNo)!=DialogResult.Yes) return;
        Shortcut(Menu,true); Shortcut(Desktop,true);
        using (var run=Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run",true)) {
            if (run!=null && (string)run.GetValue("RustyCast")=="\""+Exe+"\" --cache") run.DeleteValue("RustyCast",false);
        }
        File.Delete(Exe);
        if (String.Equals(Application.ExecutablePath,Maintenance,StringComparison.OrdinalIgnoreCase))
            File.Move(Maintenance,Path.Combine(Path.GetTempPath(),"RustyCast-"+Guid.NewGuid().ToString("N")+".exe"));
        else File.Delete(Maintenance);
        Registry.CurrentUser.DeleteSubKey(Key,false);
        if (Directory.GetFileSystemEntries(Root).Length==0) Directory.Delete(Root);
        MessageBox.Show("RustyCast a été désinstallé.","RustyCast");
    }
    static Label TextAt(Form form,string text,int y,int size,int h,Color color) {
        var label=new Label {Text=text,Left=28,Top=y,Width=448,Height=h,ForeColor=color,Font=new Font("Segoe UI",size)};
        form.Controls.Add(label);return label;
    }
    [STAThread] static int Main(string[] args) {
        if (args.Length==1 && args[0]=="--verify") {
            try {
                foreach(string file in new[]{"RustyCast.exe",Apk,"version.json"})
                    if(Hash(Resource(file))!=Hash(File.ReadAllBytes(Path.Combine(AppDomain.CurrentDomain.BaseDirectory,file))))return 2;
                return 0;
            } catch { return 3; }
        }
        Application.EnableVisualStyles();
        try {
            if (args.Length==1 && args[0]=="--uninstall") { Remove(); return 0; }
            var amber=Color.FromArgb(255,200,92);
            var paper=Color.FromArgb(247,246,242);
            var form=new Form { Text="RustyCast · Installation",Icon=Icon.ExtractAssociatedIcon(Application.ExecutablePath), ClientSize=new Size(504,382),
                BackColor=Color.FromArgb(18,20,26),ForeColor=paper,Font=new Font("Segoe UI",10),
                FormBorderStyle=FormBorderStyle.FixedDialog,MaximizeBox=false,StartPosition=FormStartPosition.CenterScreen };
            TextAt(form,"RustyCast",20,26,52,paper);
            TextAt(form,"WINDOWS 64 BITS    /    "+Version,80,10,26,amber);
            TextAt(form,"Diffuse ton écran et propose les mises à jour Android aux téléphones associés sur ton réseau local.",118,11,60,paper);
            var desktop=new CheckBox { Text="Créer un raccourci sur le bureau", Left=28, Top=186, Width=434,Height=30,Checked=true };
            form.Controls.Add(desktop);
            TextAt(form,"Sortie virtuelle facultative : installe VB-CABLE séparément. Aucun pilote ne sera installé ici.",232,10,55,Color.FromArgb(186,193,204));
            var button=new Button { Left=28,Top=305,Width=448,Height=48,Text="Installer pour mon compte",BackColor=amber,ForeColor=Color.Black,FlatStyle=FlatStyle.Flat };
            button.Click+=delegate {
                try {
                    Install(desktop.Checked);
                    MessageBox.Show("RustyCast est prêt dans le menu Démarrer. Sur le même réseau, choisis le récepteur et saisis le code affiché.","RustyCast");
                    form.Close();
                } catch(Exception e) { MessageBox.Show(e.Message,"Installation incomplète"); }
            };
            form.Controls.Add(button);
            Application.Run(form); return 0;
        }catch(Exception e){MessageBox.Show(e.Message,"RustyCast");return 1;}
    }
}
