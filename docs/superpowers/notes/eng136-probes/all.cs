var w = new StreamWriter(args[0]);
for (int cp = 0; cp < 0x110000; cp++) {
    if (cp >= 0xD800 && cp <= 0xDFFF) continue;
    var s = char.ConvertFromUtf32(cp);
    var u = s.ToUpperInvariant();
    if (u != s) w.WriteLine($"{cp:X} {char.ConvertToUtf32(u, 0):X} {u.Length}");
}
w.Close();
