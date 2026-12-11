using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;

internal sealed record SourceLine(int Number, string Text, bool Clipped);
internal sealed record Frame(string Path, string Kind, int TotalLines, IReadOnlyList<SourceLine> Lines)
{
    internal const int Limit = 262_144;
    internal const string Policy = "default-src 'none'; script-src 'none'; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'";

    internal static async Task<ReadOnlyMemory<byte>> ReadAsync(Stream input)
    {
        byte[] buffer = new byte[Limit + 1];
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        int size = 0;
        while (size < buffer.Length)
        {
            int read = await input.ReadAsync(buffer.AsMemory(size), limit.Token).ConfigureAwait(false);
            if (read == 0) break;
            size += read;
        }
        if (size == 0 || size > Limit) throw new InvalidDataException("Invalid bounded preview frame.");
        return buffer.AsMemory(0, size);
    }

    // Session transport keeps stdin alive for ownership. Read only the
    // length-prefixed frame; the caller separately watches for EOF.
    internal static async Task<ReadOnlyMemory<byte>> ReadSessionAsync(Stream input)
    {
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        byte[] prefix = new byte[4];
        await input.ReadExactlyAsync(prefix, limit.Token).ConfigureAwait(false);
        int size = System.Buffers.Binary.BinaryPrimitives.ReadInt32LittleEndian(prefix);
        if (size is < 1 or > Limit) throw new InvalidDataException("Invalid bounded preview frame.");
        byte[] bytes = new byte[size];
        await input.ReadExactlyAsync(bytes, limit.Token).ConfigureAwait(false);
        return bytes;
    }

    internal static void Fields(JsonElement item, params string[] names)
    {
        if (item.ValueKind != JsonValueKind.Object) throw new InvalidDataException("Expected object.");
        var remain = new HashSet<string>(names, StringComparer.Ordinal);
        foreach (var member in item.EnumerateObject())
        {
            if (!remain.Remove(member.Name)) throw new InvalidDataException("Unknown or duplicate property.");
        }
        if (remain.Count != 0) throw new InvalidDataException("Missing property.");
    }

    internal static bool SafePath(string path)
    {
        return path.Length is > 0 and <= 256
            && path.Split('/').All(p => p.Length > 0 && p[0] != '.' && p[^1] != '.'
                && p.All(c => char.IsAsciiLetterOrDigit(c) || c is '.' or '-' or '_'));
    }

    internal static Frame Parse(ReadOnlyMemory<byte> data)
    {
        using var json = JsonDocument.Parse(data, new JsonDocumentOptions { MaxDepth = 8 });
        var root = json.RootElement;
        Fields(root, "schema", "type", "path", "kind", "total_lines", "lines");
        if (root.GetProperty("schema").GetInt32() != 1
            || root.GetProperty("type").GetString() != "inert_local_source")
            throw new InvalidDataException("Unsupported preview frame.");
        string path = root.GetProperty("path").GetString() ?? "";
        string kind = root.GetProperty("kind").GetString() ?? "";
        int total = root.GetProperty("total_lines").GetInt32();
        var rows = root.GetProperty("lines");
        if (!SafePath(path) || kind is not ("text" or "markdown_source" or "code_source")
            || total is < 1 or > 524_289
            || rows.ValueKind != JsonValueKind.Array || rows.GetArrayLength() is < 1 or > 32)
            throw new InvalidDataException("Invalid preview metadata.");

        var lines = new List<SourceLine>();
        int previous = 0;
        foreach (var row in rows.EnumerateArray())
        {
            Fields(row, "line", "text", "clipped");
            int n = row.GetProperty("line").GetInt32();
            string text = row.GetProperty("text").GetString() ?? throw new InvalidDataException("Invalid preview line.");
            if (n < 1 || n > total || (previous != 0 && n != previous + 1) || text.Length > 4096
                || text.Any(c => (char.IsControl(c) && c != '\t') || c is '\u061c' or '\u200e' or '\u200f'
                    or >= '\u202a' and <= '\u202e' or >= '\u2066' and <= '\u2069'))
                throw new InvalidDataException("Invalid preview line bounds.");
            previous = n;
            lines.Add(new SourceLine(n, text, row.GetProperty("clipped").GetBoolean()));
        }
        return new Frame(path, kind, total, lines);
    }

    internal string Html()
    {
        var h = HtmlEncoder.Default;
        var b = new StringBuilder("<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\">");
        b.Append("<meta http-equiv=\"Content-Security-Policy\" content=\"").Append(Policy).Append("\">");
        b.Append("<style>html{color-scheme:light dark}body{font:15px system-ui;margin:0;padding:24px}h1{font-size:20px;overflow-wrap:anywhere}pre{font:14px Consolas,monospace;line-height:1.55;overflow:auto;padding:12px;border:1px solid GrayText}.n{color:GrayText}</style></head>");
        b.Append("<body><h1>").Append(h.Encode(Path)).Append("</h1><p>Fuente de sólo lectura · ")
            .Append(TotalLines).Append(" líneas · sin navegación</p><pre>");
        foreach (var line in Lines)
        {
            b.Append("<span class=\"n\">").Append(line.Number).Append(" | </span>").Append(h.Encode(line.Text));
            if (line.Clipped) b.Append(" … [recortada]");
            b.Append('\n');
        }
        return b.Append("</pre></body></html>").ToString();
    }
}
