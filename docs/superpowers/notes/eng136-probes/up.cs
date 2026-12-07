using System.Globalization;
foreach (var l in File.ReadAllLines(args[0]))
    Console.WriteLine(l.ToUpperInvariant() + "\t" + CultureInfo.InvariantCulture.TextInfo.ToUpper(l) + "\t" + l.ToUpper());
