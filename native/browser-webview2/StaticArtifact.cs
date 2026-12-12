using System.Security.Cryptography;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Xml;

internal static class StaticArtifact
{
    private static readonly HashSet<string> Tags = new(StringComparer.Ordinal)
    {
        "article", "main", "section", "header", "footer", "div", "span",
        "h1", "h2", "h3", "h4", "p", "strong", "em", "small", "pre", "code",
        "ul", "ol", "li", "table", "thead", "tbody", "tr", "th", "td"
    };
    private static readonly UTF8Encoding Utf8 = new(false, true);
    private static readonly Regex Color = new(@"\A#[0-9a-fA-F]{6}\z", RegexOptions.CultureInvariant);
    private static readonly Regex Pixels = new(@"\A(?:0|[1-9][0-9]{0,2}px)\z", RegexOptions.CultureInvariant);

    // Reconstruct rather than sanitize arbitrary HTML. This is intentionally
    // a closed XML-compatible fragment grammar, not a general HTML parser.
    internal static string Parse(ReadOnlyMemory<byte> data)
    {
        using var json = JsonDocument.Parse(data, new JsonDocumentOptions { MaxDepth = 4 });
        var root = json.RootElement;
        Frame.Fields(root, "schema", "type", "path", "sha256", "source");
        if (root.GetProperty("schema").GetInt32() != 1
            || root.GetProperty("type").GetString() != "reviewed_static_html")
            throw new InvalidDataException("Unsupported static frame.");
        string path = root.GetProperty("path").GetString() ?? "";
        string digest = root.GetProperty("sha256").GetString() ?? "";
        string source = root.GetProperty("source").GetString() ?? "";
        if (!Frame.SafePath(path) || !path.EndsWith(".html", StringComparison.Ordinal)
            || source.Length is < 1 or > 32768 || source.Any(c =>
                c is '\u061c' or '\u200e' or '\u200f' or >= '\u202a' and <= '\u202e' or >= '\u2066' and <= '\u2069'))
            throw new InvalidDataException("Invalid static source.");
        byte[] bytes = Utf8.GetBytes(source);
        if (bytes.Length > 32768 || digest != Convert.ToHexString(SHA256.HashData(bytes)).ToLowerInvariant())
            throw new InvalidDataException("Static source integrity mismatch.");

        var b = new StringBuilder("<!doctype html><html lang=\"es\"><head><meta charset=\"utf-8\">");
        b.Append("<meta http-equiv=\"Content-Security-Policy\" content=\"").Append(Frame.Policy).Append("\">");
        b.Append("<style>html{color-scheme:light dark}body{font:15px system-ui;margin:0;padding:24px;overflow-wrap:anywhere}table{border-collapse:collapse}td,th{padding:6px;border:1px solid GrayText}</style></head>");
        b.Append("<body><p>Vista estática revisada · sin scripts ni enlaces</p>");
        using var text = new StringReader(source);
        using var reader = XmlReader.Create(text, new XmlReaderSettings
        {
            DtdProcessing = DtdProcessing.Prohibit,
            XmlResolver = null,
            MaxCharactersInDocument = 32768,
            ConformanceLevel = ConformanceLevel.Document,
        });
        int nodes = 0;
        bool seenRoot = false;
        while (reader.Read())
        {
            if (++nodes > 2048 || reader.Depth > 24)
                throw new InvalidDataException("Static source complexity exceeds limit.");
            switch (reader.NodeType)
            {
                case XmlNodeType.Element:
                    string tag = reader.Name;
                    if (reader.NamespaceURI.Length != 0 || !Tags.Contains(tag))
                        throw new InvalidDataException("Unsupported static element.");
                    seenRoot = true;
                    bool empty = reader.IsEmptyElement;
                    b.Append('<').Append(tag);
                    if (reader.HasAttributes)
                    {
                        if (reader.AttributeCount != 1 || !reader.MoveToFirstAttribute()
                            || reader.Name != "style" || reader.NamespaceURI.Length != 0)
                            throw new InvalidDataException("Unsupported static attribute.");
                        b.Append(" style=\"").Append(HtmlEncoder.Default.Encode(Style(reader.Value))).Append('"');
                        reader.MoveToElement();
                    }
                    b.Append('>');
                    if (empty) b.Append("</").Append(tag).Append('>');
                    break;
                case XmlNodeType.EndElement:
                    b.Append("</").Append(reader.Name).Append('>');
                    break;
                case XmlNodeType.Text:
                case XmlNodeType.Whitespace:
                case XmlNodeType.SignificantWhitespace:
                    b.Append(HtmlEncoder.Default.Encode(reader.Value));
                    break;
                default:
                    throw new InvalidDataException("Unsupported static XML node.");
            }
        }
        if (!seenRoot) throw new InvalidDataException("Missing static document.");
        return b.Append("</body></html>").ToString();
    }

    private static string Style(string source)
    {
        if (source.Length is < 1 or > 512) throw new InvalidDataException("Invalid style bounds.");
        var result = new StringBuilder();
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (string declaration in source.Split(';', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries))
        {
            string[] parts = declaration.Split(':', 2, StringSplitOptions.TrimEntries);
            if (parts.Length != 2 || !seen.Add(parts[0]) || seen.Count > 16)
                throw new InvalidDataException("Invalid CSS declaration.");
            string name = parts[0], value = parts[1];
            bool valid = name switch
            {
                "color" or "background-color" or "border-color" => Color.IsMatch(value),
                "font-size" or "padding" or "margin" or "gap" or "border-radius" or "border-width"
                    or "width" or "max-width" or "height" => Pixels.IsMatch(value),
                "font-weight" => value is "normal" or "bold" or "400" or "600" or "700",
                "text-align" => value is "left" or "center" or "right",
                "display" => value is "block" or "inline" or "inline-block" or "flex",
                "flex-direction" => value is "row" or "column",
                "border-style" => value is "solid" or "none",
                _ => false
            };
            if (!valid) throw new InvalidDataException("Unsupported static CSS.");
            result.Append(name).Append(':').Append(value).Append(';');
        }
        if (seen.Count == 0) throw new InvalidDataException("Empty static CSS.");
        return result.ToString();
    }
}
