# Pantalla completa con imagen que cambia en cada cuadro, para que la grabadora tenga trabajo como con un juego (con el
# escritorio quieto, las grabadoras se saltean casi todo). La abre versus.ps1; sola: -Segundos 60. Se cierra con Esc.
# -Dificil agrega un fondo con ruido espacial en movimiento (como el detalle de una escena real): le cuesta lo mismo
# al encoder que un juego, para medir el preset por códec sin necesitar el juego abierto.
# -Continuo pinta a fondo perdido (sin temporizador): cambia en cada uno de los 240 cuadros por segundo, como un
# juego real. -Dificil agrega el fondo de ruido. Solas juntas miden el peor caso del encoder.
param([int]$Segundos = 60, [switch]$Dificil, [switch]$Continuo)

Add-Type -ReferencedAssemblies System.Windows.Forms, System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Windows.Forms;

public class Escena : Form {
    readonly System.Windows.Forms.Timer timer = new System.Windows.Forms.Timer();
    readonly DateTime end;
    readonly Font font = new Font("Consolas", 64, FontStyle.Bold);
    readonly Bitmap ruido;
    int frame;

    // Ruido espacial (sin correlación entre vecino): el caso más caro de codificar, peor que cualquier juego.
    // Se dibuja una sola vez sobre un lienzo del doble de la pantalla y se panea en cada cuadro. Va directo a
    // bytes de un BMP (32 bits BGRA): Image.FromStream lo abre sin LockBits ni código no administrado.
    static Bitmap Fondo(int w, int h) {
        int bw = w * 2, bh = h * 2;
        uint seed = 0x9E3779B9;
        byte[] px = new byte[bw * bh * 4];
        for (int y = 0; y < bh; y++) {
            int fila = y * bw * 4;
            for (int x = 0; x < bw; x++) {
                seed ^= 0x27D4EB2F; seed *= 0x85EBCA6B; seed ^= seed >> 11;
                uint v = seed & 0xFFFFFF;
                px[fila + x * 4] = (byte)(v & 0xFF);
                px[fila + x * 4 + 1] = (byte)((v >> 8) & 0xFF);
                px[fila + x * 4 + 2] = (byte)((v >> 16) & 0xFF);
                px[fila + x * 4 + 3] = 255;
            }
        }
        int cuerpo = px.Length, cabezal = 14 + 40;
        var bmp = new byte[cabezal + cuerpo];
        int[] cab = { cabezal, 40, bw, bh, 0x00200001, 0, 0, 0, 0 };
        bmp[0] = 0x42; bmp[1] = 0x4D; // 'BM'
        Buffer.BlockCopy(BitConverter.GetBytes(bmp.Length), 0, bmp, 2, 4);
        Buffer.BlockCopy(BitConverter.GetBytes(cab[1]), 0, bmp, 14, 4);
        Buffer.BlockCopy(BitConverter.GetBytes(cab[2]), 0, bmp, 18, 4);
        Buffer.BlockCopy(BitConverter.GetBytes(cab[3]), 0, bmp, 22, 4);
        Buffer.BlockCopy(BitConverter.GetBytes(cab[4]), 0, bmp, 26, 4);
        Buffer.BlockCopy(BitConverter.GetBytes(cuerpo), 0, bmp, 34, 4);
        Buffer.BlockCopy(px, 0, bmp, cabezal, cuerpo);
        return new Bitmap(Image.FromStream(new MemoryStream(bmp)));
    }

    readonly bool continuo;
    public Escena(int seconds, bool dificil, bool cont) { continuo = cont;
        FormBorderStyle = FormBorderStyle.None;
        Text = "VersusEscena"; // el versus la busca por título para ponerla al frente
        StartPosition = FormStartPosition.Manual;
        Bounds = Screen.PrimaryScreen.Bounds;
        TopMost = true;
        ShowInTaskbar = false;
        DoubleBuffered = true;
        BackColor = Color.Black;
        end = DateTime.Now.AddSeconds(seconds);
        KeyDown += (s, e) => { if (e.KeyCode == Keys.Escape) Close(); };
        if (dificil) ruido = Fondo(Math.Max(ClientSize.Width, 1), Math.Max(ClientSize.Height, 1));
        timer.Interval = 15;
        timer.Tick += (s, e) => { frame++; if (DateTime.Now > end) Close(); else Invalidate(); };
        if (continuo) {
            // Sin temporizador: mientras haya ventana, cada pintura agenda la siguiente en el mismo hilo de
            // mensajes. El techo ya no es el temporizador de Windows (15.6 ms) sino el costo de pintar.
            timer.Tick += (s, e) => { };
            timer.Stop();
        }
        timer.Start();
    }

    protected override void OnPaint(PaintEventArgs e) {
        frame++;
        if (DateTime.Now > end) { Close(); return; }
        Graphics g = e.Graphics;
        int w = ClientSize.Width, h = ClientSize.Height, rows = 24, rowH = h / rows + 1;
        if (ruido != null) {
            int x = (int)(((long)w * 2 - w) * frame / 900 % (w + 1)), y = (int)(((long)h * 2 - h) * frame / 600 % (h + 1));
            g.DrawImage(ruido, new Rectangle(0, 0, w, h), new Rectangle(x, y, w, h), GraphicsUnit.Pixel);
        } else {
            g.Clear(Color.FromArgb(frame % 256, (frame * 3) % 256, 96));
        }
        for (int i = 0; i < rows; i++) {
            int px = (i * 97 + frame * (4 + i % 7)) % (w + 300) - 300;
            using (var b = new SolidBrush(Color.FromArgb((i * 40 + frame) % 256, (i * 90) % 256, (255 - frame) & 255)))
                g.FillRectangle(b, px, i * rowH, 300, rowH);
        }
        g.DrawString(frame.ToString(), font, Brushes.White, w / 2 - 150, h / 2 - 50);
        if (continuo) Invalidate();
    }
}
'@

[System.Windows.Forms.Application]::Run((New-Object Escena $Segundos, ($Dificil.IsPresent -bor $Continuo.IsPresent), $Continuo.IsPresent))
