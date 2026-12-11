using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Windows.Forms;

internal static class ContextConfirmation
{
    private static bool Hash(string s) => s.Length == 64 &&
        s.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');

    internal static int Run(string[] args)
    {
        if (args.Length != 4 || !args.Skip(1).All(Hash) ||
            !Console.IsInputRedirected || !Console.IsOutputRedirected || !Environment.UserInteractive)
            throw new InvalidDataException("Context review requires a trusted interactive desktop.");
        using var input = Console.OpenStandardInput();
        var bytes = Frame.ReadAsync(input).GetAwaiter().GetResult();
        if (bytes.Length > 96 * 1024 ||
            Convert.ToHexString(SHA256.HashData(bytes.Span)).ToLowerInvariant() != args[2])
            throw new InvalidDataException("Context payload hash mismatch.");
        using var json = JsonDocument.Parse(bytes);
        var root = json.RootElement;
        Frame.Fields(root, "schema", "type", "trust", "confidentiality",
            "network_authorized", "provider_export_authorized", "source");
        if (root.GetProperty("schema").GetInt32() != 1 ||
            root.GetProperty("type").GetString() != "local_browser_context" ||
            root.GetProperty("trust").GetString() != "untrusted_data" ||
            root.GetProperty("confidentiality").GetString() != "local_only" ||
            root.GetProperty("network_authorized").GetBoolean() ||
            root.GetProperty("provider_export_authorized").GetBoolean())
            throw new InvalidDataException("Unexpected context authority.");
        using var form = new Form { Text = "RustOllama - revisar contexto local",
            Width = 820, Height = 620, StartPosition = FormStartPosition.CenterScreen,
            MinimizeBox = false, MaximizeBox = false, TopMost = true };
        var detail = new TextBox { Multiline = true, ReadOnly = true, Dock = DockStyle.Fill,
            ScrollBars = ScrollBars.Both, WordWrap = true, TabStop = false,
            Text = "Datos no confiables. Adjuntar exclusivamente al ledger local de laboratorio.\r\n" +
                "No ejecuta el modelo ni autoriza exportación.\r\nHuella: " + args[1] +
                "\r\nSHA-256: " + args[2] + "\r\nSnapshot: " + args[3] +
                "\r\n\r\n" + new UTF8Encoding(false, true).GetString(bytes.Span) };
        var bar = new FlowLayoutPanel { Dock = DockStyle.Bottom, Height = 48,
            FlowDirection = FlowDirection.RightToLeft };
        var no = new Button { Text = "Denegar", DialogResult = DialogResult.No, AutoSize = true };
        var yes = new Button { Text = "Adjuntar localmente", DialogResult = DialogResult.Yes, AutoSize = true };
        bar.Controls.Add(no);
        bar.Controls.Add(yes);
        form.Controls.Add(detail);
        form.Controls.Add(bar);
        form.AcceptButton = no;
        form.CancelButton = no;
        form.Shown += (_, _) => no.Focus();
        if (form.ShowDialog() != DialogResult.Yes) return 3;
        Console.Out.Write("APPROVED " + args[1] + "\n");
        Console.Out.Flush();
        return 0;
    }
}
