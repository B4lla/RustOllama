using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.Json;

internal static class RemoteText
{
    private const int MaxHttp = 256 * 1024 + 8192;
    // The caller is the reviewed human-only Rust adapter. This is not a
    // privilege boundary or an authenticated service. Never expose as an agent tool.
    internal static int Run(string[] args)
    {
        if (!Console.IsOutputRedirected) throw new InvalidDataException("Remote output must be redirected.");
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(8));
        if (args is ["--remote-dns", var name])
        {
            ValidateHost(name);
            var addresses = Dns.GetHostAddressesAsync(name, AddressFamily.InterNetwork, limit.Token)
                .GetAwaiter().GetResult();
            if (addresses.Length is < 1 or > 32 || addresses.Any(ip => !PublicV4(ip)))
                throw new InvalidDataException("Remote DNS answer not allowed.");
            Console.WriteLine(JsonSerializer.Serialize(addresses.Select(ip => ip.ToString())));
            return 0;
        }
        if (args is [var mode, var host, var peer, var target] && mode is ("--remote-get" or "--remote-html-get" or "--remote-json-get"))
        {
            ValidateHost(host);
            if (!IPAddress.TryParse(peer, out var address) || address.ToString() != peer || !PublicV4(address))
                throw new InvalidDataException("Remote peer not allowed.");
            ValidateTarget(target);
            byte[] wire = GetAsync(host, address, target, mode switch { "--remote-html-get" => "text/html", "--remote-json-get" => "application/json", _ => "text/plain" }, limit.Token).GetAwaiter().GetResult();
            using Stream output = Console.OpenStandardOutput();
            output.Write(wire);
            output.Flush();
            return 0;
        }
        return 2;
    }

    internal static void ValidateHost(string host)
    {
        var labels = host.Split('.');
        if (host.Length > 253 || labels.Length < 2 || labels[^1].Length < 2 ||
            !labels[^1].All(c => c is >= 'a' and <= 'z') ||
            labels[^1] is "localhost" or "local" or "internal" or "invalid" or "test" or "onion" or "arpa" or "lan" or "home" ||
            labels.Any(l => l.Length is < 1 or > 63 || l[0] == '-' || l[^1] == '-' ||
                l.StartsWith("xn--", StringComparison.Ordinal) ||
                l.Any(c => !(c is >= 'a' and <= 'z' or >= '0' and <= '9' or '-'))))
            throw new InvalidDataException("Invalid remote host.");
    }

    internal static void ValidateTarget(string target)
    {
        if (target.Length is < 1 or > 4096 || target[0] != '/' || target.StartsWith("//", StringComparison.Ordinal))
            throw new InvalidDataException("Invalid request target.");
        for (int i = 0; i < target.Length; i++)
        {
            char c = target[i];
            if (c == '%')
            {
                if (i + 2 >= target.Length || !Uri.IsHexDigit(target[i + 1]) || !Uri.IsHexDigit(target[i + 2]))
                    throw new InvalidDataException("Invalid request escape.");
                int value = Uri.FromHex(target[i + 1]) * 16 + Uri.FromHex(target[i + 2]);
                if (value < 32 || value == 127 || value == 92)
                    throw new InvalidDataException("Invalid escaped request character.");
                i += 2;
            }
            else if (!char.IsAsciiLetterOrDigit(c) && !"-._~!$&'()*+,;=:@/?".Contains(c))
                throw new InvalidDataException("Invalid request character.");
        }
    }

    internal static bool PublicV4(IPAddress ip)
    {
        if (ip.AddressFamily != AddressFamily.InterNetwork) return false;
        byte[] b = ip.GetAddressBytes();
        int a = b[0], second = b[1], c = b[2], d = b[3];
        return !(a is 0 or 10 or 127 or >= 224 ||
            a == 100 && second is >= 64 and <= 127 ||
            a == 169 && second == 254 || a == 172 && second is >= 16 and <= 31 ||
            a == 192 && (second == 168 || second == 0 && c is 0 or 2 || second == 88 && c == 99) ||
            a == 198 && (second is 18 or 19 || second == 51 && c == 100) ||
            a == 203 && second == 0 && c == 113 || a == 168 && second == 63 && c == 129 && d == 16);
    }

    private static async Task<byte[]> GetAsync(string host, IPAddress address, string target, string media, CancellationToken ct)
    {
        using var client = new TcpClient(AddressFamily.InterNetwork);
        await client.ConnectAsync(address, 443, ct).ConfigureAwait(false);
        if (client.Client.RemoteEndPoint is not IPEndPoint peer || !peer.Address.Equals(address) || peer.Port != 443)
            throw new InvalidDataException("Connected peer differs from review.");
        using var tls = new SslStream(client.GetStream(), leaveInnerStreamOpen: false);
        await tls.AuthenticateAsClientAsync(new SslClientAuthenticationOptions
        {
            TargetHost = host,
            AllowRenegotiation = false,
            ApplicationProtocols = new List<SslApplicationProtocol> { SslApplicationProtocol.Http11 },
            // System trust/hostname checks remain enabled. Online chain retrieval
            // and OS DNS routing are not an OS egress isolation guarantee.
            CertificateRevocationCheckMode = X509RevocationMode.NoCheck,
        }, ct).ConfigureAwait(false);
        if (!tls.IsAuthenticated || !tls.IsEncrypted || !tls.IsSigned ||
            tls.NegotiatedApplicationProtocol != default && tls.NegotiatedApplicationProtocol != SslApplicationProtocol.Http11)
            throw new InvalidDataException("TLS verification did not complete.");
        byte[] request = Encoding.ASCII.GetBytes("GET " + target + " HTTP/1.1\r\nHost: " + host +
            "\r\nConnection: close\r\nAccept: " + media + "\r\nAccept-Encoding: identity\r\n\r\n");
        await tls.WriteAsync(request, ct).ConfigureAwait(false);
        await tls.FlushAsync(ct).ConfigureAwait(false);
        using var wire = new MemoryStream();
        byte[] buffer = new byte[4096];
        while (true)
        {
            int read = await tls.ReadAsync(buffer, ct).ConfigureAwait(false);
            if (read == 0) break;
            if (wire.Length + read > MaxHttp) throw new InvalidDataException("Remote response exceeds limit.");
            wire.Write(buffer, 0, read);
        }
        return wire.ToArray();
    }
}
