using System.Net;
using System.Windows.Forms;

internal static class RemoteConfirmation
{
    internal static int Run(string[] args)
    {
        if (!Console.IsOutputRedirected || args.Length != 6)
            throw new InvalidDataException("Confirmation arguments rejected.");
        string effect = args[1], url = args[2], peer = args[3], media = args[4], hash = args[5];
        if (effect is not ("DNS" or "GET") ||
            media is not ("text/plain" or "text/html" or "application/json") ||
            hash.Length != 64 || hash.Any(c => !(c is >= '0' and <= '9' or >= 'a' and <= 'f')) ||
            !url.StartsWith("https://", StringComparison.Ordinal) || url.Length > 4096)
            throw new InvalidDataException("Invalid reviewed confirmation.");
        int slash = url.IndexOf('/', 8);
        if (slash < 0) throw new InvalidDataException("Missing reviewed path.");
        RemoteText.ValidateHost(url[8..slash]);
        RemoteText.ValidateTarget(url[slash..]);
        if (effect == "DNS")
        {
            if (peer.Length != 0) throw new InvalidDataException("Unexpected DNS peer.");
        }
        else if (!IPEndPoint.TryParse(peer, out var address) ||
                 address.Port != 443 || !RemoteText.PublicV4(address.Address) ||
                 address.ToString() != peer)
            throw new InvalidDataException("Invalid reviewed GET peer.");
        // Verify mode can never issue approval.
        if (args[0] == "--verify-remote-confirm")
        {
            Console.WriteLine("PASS: reviewed confirmation arguments");
            return 0;
        }
        if (args[0] != "--remote-confirm" || !Environment.UserInteractive)
            throw new InvalidDataException("Interactive desktop required.");
        using var form = new Form { Text = "RustOllama - autorización de red",
            Width = 740, Height = 410, StartPosition = FormStartPosition.CenterScreen,
            MinimizeBox = false, MaximizeBox = false, TopMost = true };
        var detail = new TextBox { Multiline = true, ReadOnly = true, Dock = DockStyle.Fill,
            ScrollBars = ScrollBars.Vertical, WordWrap = true, TabStop = false,
            Text = "Autorizar únicamente esta operación?\r\n\r\nOperación: " + effect +
                "\r\nURL: " + url + "\r\nMedia: " + media +
                "\r\nIP: " + (effect == "DNS" ? "(a resolver)" : peer) +
                "\r\nHuella: " + hash +
                "\r\n\r\nNo concede permiso para otras URLs ni para agentes." };
        var bar = new FlowLayoutPanel { Dock = DockStyle.Bottom, Height = 48,
            FlowDirection = FlowDirection.RightToLeft };
        var no = new Button { Text = "Denegar", DialogResult = DialogResult.No, AutoSize = true };
        var yes = new Button { Text = "Autorizar", DialogResult = DialogResult.Yes, AutoSize = true };
        bar.Controls.Add(no);
        bar.Controls.Add(yes);
        form.Controls.Add(detail);
        form.Controls.Add(bar);
        form.AcceptButton = no;
        form.CancelButton = no;
        form.Shown += (_, _) => no.Focus();
        if (form.ShowDialog() != DialogResult.Yes) return 3;
        Console.Out.Write("APPROVED " + hash + "\n");
        Console.Out.Flush();
        return 0;
    }
}
