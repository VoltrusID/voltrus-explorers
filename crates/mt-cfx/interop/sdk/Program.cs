// Interop harness: the official IPC-CFX SDK against Voltrus (mt-cfx).
//
//   gen <dir>                          write one SDK-made envelope per message type to <dir>/<Name>.json
//   read <dir>                         read every <dir>/*.json with CFXEnvelope.FromJson; report per file whether the
//                                      SDK typed it as its MessageName and which fields it lost or changed
//   endpoint <uri> <handle> <seconds>  open an SDK endpoint taking requests at <uri> (answers GetEndpointInformation,
//                                      AreYouThere) and print each request it gets
//   request <uri> <target> <kind>      send GetEndpointInformation | AreYouThere | IdentifyUnits | Unsupported to an
//                                      endpoint and print the response; for amqps://, CFX_SDK_TRUST_SHA256 (a CA's
//                                      SHA-256 fingerprint) makes the SDK accept only a server whose chain has it
//   publish <broker> <address> <n>     publish <n> rounds of the sample messages to a broker address (gzip, the SDK's default)
//   subscribe <broker> <address> <s>   subscribe to a broker address for <s> seconds and print what arrives
//
// Every result is one JSON object per line on stdout; run.sh reads them.

using CFX;
using CFX.Production;
using CFX.Production.Assembly;
using CFX.Production.Processing;
using CFX.ResourcePerformance;
using CFX.Sensor.Identification;
using CFX.Structures;
using CFX.Transport;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;

static class Program
{
    const string Me = "SDK.INTEROP";

    static int Main(string[] args)
    {
        if (args.Length == 0) { Console.Error.WriteLine("usage: see Program.cs"); return 2; }
        try
        {
            switch (args[0])
            {
                case "gen": return Gen(args[1]);
                case "read": return Read(args[1]);
                case "endpoint": return Endpoint(args[1], args[2], int.Parse(args[3]));
                case "request": return Request(args[1], args[2], args[3]);
                case "publish": return Publish(args[1], args[2], int.Parse(args[3]));
                case "subscribe": return Subscribe(args[1], args[2], int.Parse(args[3]));
                default: Console.Error.WriteLine($"unknown command {args[0]}"); return 2;
            }
        }
        catch (Exception ex)
        {
            Emit(new JObject { ["event"] = "exception", ["error"] = ex.ToString() });
            return 1;
        }
    }

    static void Emit(JObject o) => Console.WriteLine(o.ToString(Formatting.None));

    static readonly DateTime At = new DateTime(2026, 12, 8, 11, 25, 18, 400, DateTimeKind.Local);

    static Fault SampleFault() => new Fault
    {
        TransactionID = Guid.Parse("0b9f3a52-4f43-4b8a-9d55-0f6d1c2e7a01"),
        Cause = FaultCause.MechanicalFailure,
        Severity = FaultSeverity.Error,
        FaultCode = "RF-CONV-017",
        FaultOccurrenceId = Guid.Parse("6f1c1b4e-9a63-4c4f-a0a3-6d3b8e2f9c10"),
        Lane = 1,
        Stage = new Stage { StageSequence = 11, StageName = "Cooling", StageType = StageType.Work },
        SideLocation = SideLocation.Left,
        AccessType = AccessType.Local,
        Description = "Conveyor jam at the oven exit",
        DescriptionTranslations = new Dictionary<string, string> { ["de"] = "Förderbandstau am Ofenausgang" },
        OccurredAt = At,
        DueDateTime = null,
    };

    static List<UnitPosition> SampleUnits() => new List<UnitPosition>
    {
        new UnitPosition { UnitIdentifier = "PCB-00042-1", PositionNumber = 1, PositionName = "Circuit 1", X = 60, Y = 40, Rotation = 0, Status = UnitStatus.Pass },
        new UnitPosition { UnitIdentifier = "PCB-00042-2", PositionNumber = 2, PositionName = "Circuit 2", X = 170, Y = 40, Z = 1.6, Rotation = 180, FlipX = true, Status = UnitStatus.Fail },
    };

    static Endpoint SampleEndpoint(string handle) => new Endpoint
    {
        CFXHandle = handle,
        CFXVersion = CFXEnvelope.CFXVERSION,
        RequestNetworkUri = "amqp://127.0.0.1:5673",
        RequestTargetAddress = handle,
        UniqueIdentifier = "SDK-0001",
        FriendlyName = "SDK interop endpoint",
        Vendor = "IPC CFX SDK",
        ModelNumber = "INTEROP-1",
        SerialNumber = "SN-0001",
        SoftwareVersion = "2.1.1",
        FirmwareVersion = "1.0",
        OperatingSystem = CFX.Structures.OperatingSystem.UbuntuLinux,
        OperatingSystemPlatform = OperatingSystemPlatform.Platform64bit,
        OperatingSystemVersion = "22.04",
        Stages = new List<StageInformation> { new StageInformation { Stage = new Stage { StageSequence = 1, StageName = "Head 1", StageType = StageType.Work } } },
        NumberOfLanes = 2,
        HermesInformation = new HermesInformation { Enabled = true, Version = "1.6" },
        OperatingRequirements = new OperatingRequirements { MinimumHumidity = 30, MaximumHumidity = 70, MinimumTemperature = 18, MaximumTemperature = 28 },
        SupportedTopics = new List<SupportedTopic> { new SupportedTopic { TopicName = "CFX.ResourcePerformance", TopicSupportType = TopicSupportType.Publisher, SupportedMessages = new List<string> { "StationStateChanged", "FaultOccurred" } } },
        SupportedPCBDimensions = new DimensionalConstraints { MinimumLength = 50, MaximumLength = 510, MinimumWidth = 50, MaximumWidth = 460, MaximumThickness = 4 },
        SleepStates = new List<SleepState> { new SleepState { SleepName = "Idle", PowerSaving = 0.35, WakeupTime = TimeSpan.FromSeconds(15) } },
    };

    static List<CFXMessage> Samples() => new List<CFXMessage>
    {
        new StationStateChanged { OldState = ResourceState.SBY_NoProductStarved, OldStateDuration = TimeSpan.FromMilliseconds(4520), NewState = ResourceState.PRD_RegularWork, RelatedFault = null },
        new FaultOccurred { Fault = SampleFault() },
        new FaultCleared { FaultOccurrenceId = Guid.Parse("6f1c1b4e-9a63-4c4f-a0a3-6d3b8e2f9c10"), Operator = new Operator { OperatorIdentifier = "OP-0042", ActorType = ActorType.Human, FirstName = "Sam", LastName = "Lee", LoginName = "slee" } },
        new WorkStarted { PrimaryIdentifier = "PCB-00042", HermesIdentifier = "H-00000042", TransactionID = Guid.Parse("2e5c6b1a-7d0f-4c3e-8a9b-1c2d3e4f5a6b"), Lane = 1, Units = SampleUnits(), RecipeName = "CTRL-BOARD-A", Revision = "C", RelevantSurface = Surface.PrimarySurface, WorkOrderIdentifier = new WorkOrderIdentifier { WorkOrderId = "WO-2026-0917", Batch = "B-12" } },
        new WorkCompleted { TransactionID = Guid.Parse("2e5c6b1a-7d0f-4c3e-8a9b-1c2d3e4f5a6b"), Result = WorkResult.Failed, PrimaryIdentifier = "PCB-00042", HermesIdentifier = "H-00000042", Units = SampleUnits(), PerformanceImpacts = new List<PerformanceImpact> { new PerformanceImpact { Cause = PerformanceImpactCause.LowFeederSpeed } } },
        new UnitsProcessed { TransactionId = Guid.Parse("2e5c6b1a-7d0f-4c3e-8a9b-1c2d3e4f5a6b"), OverallResult = ProcessingResult.Failed, UnitProcessData = new List<ProcessedUnit> { new ProcessedUnit { UnitIdentifier = "PCB-00042-1", UnitPositionNumber = 1, UnitResult = ProcessingResult.Succeeded }, new ProcessedUnit { UnitIdentifier = "PCB-00042-2", UnitPositionNumber = 2, UnitResult = ProcessingResult.Failed } } },
        new MaterialsInstalled { TransactionId = Guid.Parse("2e5c6b1a-7d0f-4c3e-8a9b-1c2d3e4f5a6b"), InstalledMaterials = new List<InstalledMaterial> { new InstalledMaterial { UnitIdentifier = "PCB-00042-1", UnitPositionNumber = 1, QuantityInstalled = 24, QuantityNonInstalled = 1, Material = new MaterialPackage { UniqueIdentifier = "REEL-CAP-0402-100N-003", InternalPartNumber = "CAP-0402-100N", Quantity = 4976, BatchId = "LOT-2611" }, InstalledComponents = new List<InstalledComponent> { new InstalledComponent { ReferenceDesignator = "C101", InstalledUnitIdentifier = "PCB-00042-1", InstallationTime = At } } } } },
        new IdentifiersRead { PrimaryIdentifier = "PCB-00042", HermesIdentifier = "H-00000042", Units = SampleUnits() },
        new IdentifiersNotRead { PositionsNotRead = new List<int> { 2 } },
        new IdentifyUnitsRequest(),
        new IdentifyUnitsResponse { Result = new RequestResult { Result = StatusResult.Success, ResultCode = 0, Message = "OK" }, PrimaryIdentifier = "PCB-00042", Units = SampleUnits() },
        new EndpointConnected { CFXHandle = "SDK.LINE.PLACER", RequestNetworkUri = "amqp://127.0.0.1:5673", RequestTargetAddress = "SDK.LINE.PLACER" },
        new EndpointShuttingDown { CFXHandle = "SDK.LINE.PLACER" },
        new Heartbeat { CFXHandle = "SDK.LINE.PLACER", HeartbeatFrequency = TimeSpan.FromSeconds(10), ActiveFaults = new List<Fault> { SampleFault() } },
        new GetEndpointInformationRequest { CFXHandle = "SDK.LINE.PLACER" },
        new GetEndpointInformationResponse { Result = new RequestResult { Result = StatusResult.Success }, EndpointInformation = SampleEndpoint("SDK.LINE.PLACER") },
        new AreYouThereRequest { CFXHandle = "SDK.LINE.PLACER" },
        new AreYouThereResponse { Result = new RequestResult { Result = StatusResult.Success }, CFXHandle = "SDK.LINE.PLACER", RequestNetworkUri = "amqp://127.0.0.1:5673", RequestTargetAddress = "SDK.LINE.PLACER" },
        new NotSupportedResponse { RequestResult = new RequestResult { Result = StatusResult.Failed, ResultCode = -1, Message = "Not supported" } },
    };

    static CFXEnvelope Wrap(CFXMessage msg)
    {
        var env = new CFXEnvelope(msg) { Source = "SDK.LINE.PLACER", TimeStamp = At };
        env.UniqueID = Guid.Parse("9a1d2c3b-4e5f-4a6b-8c7d-0e1f2a3b4c5d");
        var name = msg.GetType().Name;
        if (name.EndsWith("Request")) { env.Target = "VOLTRUS.LINE.AOI01"; env.RequestID = "REQUEST-1f2e3d4c-5b6a-4978-8695-a4b3c2d1e0f9"; }
        if (name.EndsWith("Response")) { env.Target = "VOLTRUS.TOOLS"; env.RequestID = "REQUEST-1f2e3d4c-5b6a-4978-8695-a4b3c2d1e0f9"; }
        return env;
    }

    static int Gen(string dir)
    {
        Directory.CreateDirectory(dir);
        foreach (var msg in Samples())
        {
            var env = Wrap(msg);
            System.IO.File.WriteAllText(Path.Combine(dir, msg.GetType().Name + ".json"), env.ToJson(true) + "\n");
            Emit(new JObject { ["event"] = "generated", ["name"] = env.MessageName });
        }
        // An SDK batch: several envelopes in one JSON array.
        var batch = Samples().Take(3).Select(Wrap).ToList();
        System.IO.File.WriteAllText(Path.Combine(dir, "_batch.json"), CFX.Utilities.CFXJsonSerializer.SerializeObject(batch, true) + "\n");
        return 0;
    }

    static int Read(string dir)
    {
        int failures = 0;
        foreach (var file in Directory.GetFiles(dir, "*.json").OrderBy(f => f))
        {
            var text = System.IO.File.ReadAllText(file);
            var result = new JObject { ["event"] = "read", ["file"] = Path.GetFileName(file) };
            try
            {
                var env = CFXEnvelope.FromJson(text);
                var typeName = env.MessageBody?.GetType().FullName;
                result["messageName"] = env.MessageName;
                result["bodyType"] = typeName;
                bool typed = env.MessageBody is CFXMessage && typeName == env.MessageName;
                var reserialized = env.ToJson();
                var diffs = Compare(Parse(text), Parse(reserialized));
                result["typed"] = typed;
                result["diffs"] = new JArray(diffs);
                result["ok"] = typed && diffs.Count == 0;
                result["sdkJson"] = JObject.Parse(reserialized);
                if (!(typed && diffs.Count == 0)) failures++;
            }
            catch (Exception ex)
            {
                result["ok"] = false;
                result["error"] = ex.GetType().Name + ": " + ex.Message;
                failures++;
            }
            Emit(result);
        }
        return failures == 0 ? 0 : 1;
    }

    static JToken Parse(string text)
    {
        using var reader = new JsonTextReader(new StringReader(text)) { DateParseHandling = DateParseHandling.None };
        return JToken.ReadFrom(reader);
    }

    // Every leaf of what Voltrus wrote must come back from the SDK with the same value: a field the SDK does not
    // know is lost, a value it read differently is changed.
    static List<string> Compare(JToken input, JToken output, string path = "")
    {
        var diffs = new List<string>();
        if (input is JObject io)
        {
            var oo = output as JObject;
            foreach (var prop in io.Properties())
            {
                if (prop.Name == "$type") continue;
                var match = oo?.Properties().FirstOrDefault(p => string.Equals(p.Name, prop.Name, StringComparison.OrdinalIgnoreCase));
                var here = path == "" ? prop.Name : path + "." + prop.Name;
                if (match == null)
                {
                    if (prop.Value.Type != JTokenType.Null) diffs.Add($"lost {here}");
                    continue;
                }
                diffs.AddRange(Compare(prop.Value, match.Value, here));
            }
            return diffs;
        }
        if (input is JArray ia)
        {
            var oa = output as JArray;
            if (oa == null || oa.Count != ia.Count) { diffs.Add($"changed {path}: list length"); return diffs; }
            for (int i = 0; i < ia.Count; i++) diffs.AddRange(Compare(ia[i], oa[i], $"{path}[{i}]"));
            return diffs;
        }
        if (!SameLeaf(input, output)) diffs.Add($"changed {path}: {input.ToString(Formatting.None)} -> {output?.ToString(Formatting.None)}");
        return diffs;
    }

    static bool SameLeaf(JToken a, JToken b)
    {
        if (b == null) return a.Type == JTokenType.Null;
        if (JToken.DeepEquals(a, b)) return true;
        var sa = a.Type == JTokenType.String ? (string)a : a.ToString(Formatting.None);
        var sb = b.Type == JTokenType.String ? (string)b : b.ToString(Formatting.None);
        if (sa == sb) return true;
        if (DateTimeOffset.TryParse(sa, out var da) && DateTimeOffset.TryParse(sb, out var db) && sa.Contains('T') && sb.Contains('T')) return da == db;
        if (Guid.TryParse(sa, out var ga) && Guid.TryParse(sb, out var gb)) return ga == gb;
        if (TimeSpan.TryParse(sa, out var ta) && TimeSpan.TryParse(sb, out var tb) && sa.Contains(':')) return ta == tb;
        if (double.TryParse(sa, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var na)
            && double.TryParse(sb, System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var nb)) return na == nb;
        return false;
    }

    static CFXEnvelope Answer(string handle, CFXEnvelope request)
    {
        Emit(new JObject { ["event"] = "request", ["messageName"] = request.MessageName, ["source"] = request.Source, ["target"] = request.Target, ["requestId"] = request.RequestID, ["typed"] = request.MessageBody is CFXMessage });
        switch (request.MessageBody)
        {
            case GetEndpointInformationRequest _:
                return new CFXEnvelope(new GetEndpointInformationResponse { Result = new RequestResult { Result = StatusResult.Success }, EndpointInformation = SampleEndpoint(handle) });
            case AreYouThereRequest _:
                return new CFXEnvelope(new AreYouThereResponse { Result = new RequestResult { Result = StatusResult.Success }, CFXHandle = handle, RequestNetworkUri = "amqp://127.0.0.1", RequestTargetAddress = handle });
            default:
                return null; // the SDK answers NotSupportedResponse
        }
    }

    static int Endpoint(string uri, string handle, int seconds)
    {
        using var endpoint = new AmqpCFXEndpoint();
        endpoint.OnRequestReceived += request => Answer(handle, request);
        endpoint.Open(handle, new Uri(uri));
        Emit(new JObject { ["event"] = "listening", ["uri"] = uri, ["handle"] = handle });
        Thread.Sleep(TimeSpan.FromSeconds(seconds));
        endpoint.Close();
        return 0;
    }

    static int Request(string uri, string target, string kind)
    {
        using var endpoint = new AmqpCFXEndpoint();
        endpoint.Open(Me);
        CFXMessage body = kind switch
        {
            "GetEndpointInformation" => new GetEndpointInformationRequest { CFXHandle = target },
            "AreYouThere" => new AreYouThereRequest { CFXHandle = target },
            "IdentifyUnits" => new IdentifyUnitsRequest(),
            _ => new CFX.Production.GetActiveRecipeRequest(),
        };
        var trust = (Environment.GetEnvironmentVariable("CFX_SDK_TRUST_SHA256") ?? "").Replace(":", "").ToUpperInvariant();
        var checkedCert = new JObject();
        if (trust.Length > 0)
        {
            // The SDK accepts any server certificate for a request unless this handler says Invalid.
            endpoint.OnValidateCertificate += (source, certificate, chain, errors) =>
            {
                var hashes = new List<string>();
                if (certificate != null) hashes.Add(new X509Certificate2(certificate).GetCertHashString(HashAlgorithmName.SHA256));
                if (chain != null)
                    foreach (var element in chain.ChainElements) hashes.Add(element.Certificate.GetCertHashString(HashAlgorithmName.SHA256));
                bool match = hashes.Contains(trust);
                checkedCert["subject"] = certificate?.Subject;
                checkedCert["chain"] = new JArray(hashes);
                checkedCert["trusted"] = match;
                return match ? ValidateCertificateResult.Valid : ValidateCertificateResult.Invalid;
            };
        }
        var request = new CFXEnvelope(body) { Target = target };
        var response = endpoint.ExecuteRequest(uri, request);
        var result = new JObject { ["event"] = "response", ["kind"] = kind };
        if (trust.Length > 0) result["certificate"] = checkedCert;
        if (response == null) { result["ok"] = false; result["error"] = "no response"; Emit(result); return 1; }
        result["messageName"] = response.MessageName;
        result["bodyType"] = response.MessageBody?.GetType().FullName;
        result["requestIdMatches"] = response.RequestID == request.RequestID;
        result["source"] = response.Source;
        result["target"] = response.Target;
        result["ok"] = response.MessageBody is CFXMessage && response.MessageBody.GetType().FullName == response.MessageName && response.RequestID == request.RequestID;
        result["sdkJson"] = JObject.Parse(response.ToJson());
        Emit(result);
        return (bool)result["ok"] ? 0 : 1;
    }

    static int Publish(string broker, string address, int rounds)
    {
        using var endpoint = new AmqpCFXEndpoint();
        endpoint.Open("SDK.LINE.PLACER");
        endpoint.AddPublishChannel(new Uri(broker), address);
        int sent = 0;
        for (int round = 0; round < rounds; round++)
        {
            foreach (var msg in Samples())
            {
                var env = new CFXEnvelope(msg) { Source = "SDK.LINE.PLACER" };
                endpoint.Publish(env);
                sent++;
            }
        }
        // The SDK publishes from a spool on its own thread: give it time to drain before closing.
        for (int i = 0; i < 50 && endpoint.GetSpoolSize(new AmqpChannelAddress { Uri = new Uri(broker), Address = address }) > 0; i++) Thread.Sleep(100);
        Thread.Sleep(1000);
        Emit(new JObject { ["event"] = "published", ["count"] = sent, ["codec"] = AmqpCFXEndpoint.Codec.ToString() });
        endpoint.Close();
        return 0;
    }

    static int Subscribe(string broker, string address, int seconds)
    {
        using var endpoint = new AmqpCFXEndpoint();
        endpoint.OnCFXMessageReceived += (source, env) =>
        {
            Emit(new JObject
            {
                ["event"] = "received",
                ["messageName"] = env.MessageName,
                ["bodyType"] = env.MessageBody?.GetType().FullName,
                ["typed"] = env.MessageBody is CFXMessage && env.MessageBody.GetType().FullName == env.MessageName,
                ["source"] = env.Source,
                ["sdkJson"] = JObject.Parse(env.ToJson()),
            });
        };
        endpoint.OnMalformedMessageReceived += (source, message) =>
            Emit(new JObject { ["event"] = "malformed", ["message"] = message });
        endpoint.Open(Me);
        endpoint.AddSubscribeChannel(new Uri(broker), address);
        Emit(new JObject { ["event"] = "subscribed", ["address"] = address });
        Thread.Sleep(TimeSpan.FromSeconds(seconds));
        endpoint.Close();
        return 0;
    }
}
