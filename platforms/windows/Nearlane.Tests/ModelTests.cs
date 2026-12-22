using System.Globalization;
using System.Text;
using System.Text.Json;
using Nearlane.App;
using Xunit;

/// An engine that answers with what a test gives it.
sealed class FakeEngine : IEngine
{
    public List<string> Requests { get; } = [];
    public Func<string, string> Reply { get; set; } = _ => """{"ok":null}""";
    public Func<Task> Start { get; set; } = () => Task.CompletedTask;

    public Task Prepare(CancellationToken cancel) => Start();

    public Task Answers { get; set; } = Task.CompletedTask;

    public async Task<ReadOnlyMemory<byte>> Exchange(byte[] request, CancellationToken cancel)
    {
        await Answers;
        Requests.Add(Encoding.UTF8.GetString(request));
        return Encoding.UTF8.GetBytes(Reply(Requests[^1]));
    }
}

public class ModelTests
{
    readonly FakeEngine engine = new();
    readonly AppModel model;

    public ModelTests()
    {
        CultureInfo.CurrentCulture = CultureInfo.CurrentUICulture = new("en-US");
        model = new(engine);
    }

    static Snapshot Load(string name) =>
        JsonSerializer.Deserialize(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "ui-states", $"{name}.json")), Json.Default.Snapshot)!;

    public static TheoryData<string> States =>
        [.. Directory.GetFiles(Path.Combine(AppContext.BaseDirectory, "ui-states"), "*.json").Select(file => Path.GetFileNameWithoutExtension(file))];

    [Theory, MemberData(nameof(States))]
    public void EveryStateHasWords(string name)
    {
        model.Show(Load(name));
        Assert.All(model.Transfers, row => Assert.All([row.Title, row.Summary, row.Spoken], text => Assert.NotEqual("", text)));
        Assert.All(model.Transfers.Where(row => row.IsFailed), row => Assert.NotEqual("", row.Remarks));
        Assert.All(model.Approvals, row => Assert.All([row.Title, row.Advice, row.Details], text => Assert.NotEqual("", text)));
        Assert.Equal(model.Pane.OfType<DeviceRow>().Any(), model.HasRecipient);
    }

    [Theory]
    [InlineData(0, "0 B")]
    [InlineData(999, "999 B")]
    [InlineData(1000, "0.98 KB")]
    [InlineData(1536, "1.50 KB")]
    [InlineData(12_900_000, "12.3 MB")]
    [InlineData(1_073_000_000, "1.00 GB")]
    public void SizesReadLikeInExplorer(long bytes, string expected) => Assert.Equal(expected, Format.Size(bytes));

    [Theory]
    [InlineData("https://example.com/a?b=c", true)]
    [InlineData(" http://example.com ", true)]
    [InlineData("https://example.com and more", false)]
    [InlineData("file:///C:/Windows/System32/calc.exe", false)]
    [InlineData("ms-settings:network", false)]
    [InlineData("javascript:alert(1)", false)]
    public void OnlyWebLinksCanBeOpened(string text, bool opens) => Assert.Equal(opens, Format.Link(text) is not null);

    [Fact]
    public void RowsStayTheSameObjectsWhileTheyChange()
    {
        var before = Load("busy");
        model.Show(before);
        var rows = model.Transfers.ToList();
        var changes = 0;
        model.Transfers.CollectionChanged += (_, _) => changes++;

        model.Show(before with { Transfers = [before.Transfers[0] with { BytesDone = before.Transfers[0].BytesTotal }, .. before.Transfers.Skip(1)] });
        Assert.Equal(0, changes);
        Assert.Equal(1, rows[0].Progress);

        model.Show(before with { Transfers = [.. before.Transfers.Skip(1).Reverse()] });
        Assert.Equal([.. rows.Skip(1).Reverse()], model.Transfers);
    }

    [Fact]
    public void ARecipientStaysChosenWhenItIsPaired()
    {
        var before = Load("normal");
        model.Show(before);
        var stranger = model.Pane.OfType<DeviceRow>().First(row => !row.IsOwn);
        model.Recipient = stranger;
        model.Show(before with { Devices = [.. before.Devices.Select(device => device with { Trusted = true })] });
        Assert.Equal(stranger.Id, model.Recipient.Id);
        Assert.NotSame(stranger, model.Recipient);
        Assert.Contains(model.Recipient, model.Pane);
    }

    [Fact]
    public async Task ADraftNeverMovesToAnotherDevice()
    {
        var before = Load("normal");
        model.Show(before);
        var chosen = model.Recipient!;
        model.Draft.Message = "only for you";
        var without = before with { Devices = [.. before.Devices.Where(device => device.Id != chosen.Id)] };

        model.Show(without);
        Assert.Same(chosen, model.Recipient);
        Assert.False(model.CanSend);
        Assert.Equal(Words.ErrorNotFound, chosen.OfflineHint);
        await model.SendDraft();
        Assert.Empty(engine.Requests);
        Assert.Equal("only for you", model.Draft.Message);

        model.Show(before);
        Assert.True(model.CanSend);
        model.Draft.Clear();
        model.Show(without);
        Assert.Equal(chosen.Id, model.Recipient!.Id);
    }

    [Theory]
    [InlineData("nl-0123ABCD (2)", "0123abcd", true)]
    [InlineData("nl-0123abcd", "0123abce", false)]
    [InlineData("nl-0123", "0123abcd", false)]
    public void ARecipientKeepsItsPlaceWhenPairingChangesItsId(string label, string start, bool isSame)
    {
        var state = Load("normal");
        var stranger = state.Devices[0] with { Id = label, Trusted = false };
        var own = stranger with { Id = start.PadRight(64, '0'), Trusted = true };
        model.Show(state with { Devices = [state.Devices[1], stranger], Transfers = [] });
        model.Recipient = model.Pane.OfType<DeviceRow>().First(row => row.Id == label);
        model.Show(state with { Devices = [state.Devices[1], own], Transfers = [] });
        Assert.Equal(isSame ? own.Id : label, model.Recipient.Id);
        Assert.Equal(!isSame, model.Recipient.IsGone);
    }

    [Fact]
    public void NotificationsTakeAnyText()
    {
        var brief = Format.Brief("a\u0001\uFFFE" + string.Concat(Enumerable.Repeat("🖥", 300)));
        Assert.Equal(brief, System.Xml.XmlConvert.VerifyXmlChars(brief));
        Assert.StartsWith("a  🖥", brief);
        Assert.EndsWith("🖥…", brief);
        Assert.Equal("Hi", Format.Brief("Hi"));
    }

    [Fact]
    public void FilesThatCannotBeReadAreReported()
    {
        model.Add([Environment.ProcessPath!, "", "relative.txt"]);
        Assert.Equal([Environment.ProcessPath!], model.Draft.Files.Select(file => file.Path));
        Assert.Equal(Words.ErrorSourceUnreadable, model.Failure);
    }

    [Fact]
    public void NothingIsSearchedWithoutANetwork()
    {
        var state = Load("empty");
        model.Show(state with { ThisDevice = state.ThisDevice with { Addresses = [], DiscoveryError = null } });
        Assert.DoesNotContain(model.Pane, entry => entry is PaneHint { Text: var text } && text != Words.DevicesMineNone);
        Assert.Equal(Fix.Network, model.Problem!.Fix);
    }

    [Fact]
    public void AMissingCodeIsAWarning()
    {
        var approval = Load("questions").Approvals[0];
        Assert.EndsWith(Words.ApprovalNoCode, new ApprovalRow(approval with { Code = "" }).Advice);
        Assert.DoesNotContain(Words.ApprovalNoCode, new ApprovalRow(approval).Advice);
        var transfer = Load("busy").Transfers[0] with { Status = Status.Waiting, Code = null, Trusted = false, Error = null };
        Assert.False(new TransferRow(transfer).HasCompare);
        Assert.Equal(Words.ApprovalNoCode, transfer.Remarks());
        Assert.Equal("", (transfer with { Trusted = true }).Remarks());
    }

    [Fact]
    public async Task AServiceThatKeepsFailingIsLeftAlone()
    {
        var starts = 0;
        engine.Start = () => throw new EngineException("not_running", "", output: $"reason {++starts}");
        using var stop = new CancellationTokenSource();
        var following = model.Follow(stop.Token);
        for (var i = 0; i < 100 && model.Problem?.Fix != Fix.Restart; i++) await Task.Delay(100, TestContext.Current.CancellationToken);
        Assert.Equal(3, starts);
        Assert.EndsWith("reason 3", model.Problem!.Text);

        model.Restart();
        for (var i = 0; i < 100 && starts == 3; i++) await Task.Delay(10, TestContext.Current.CancellationToken);
        Assert.Equal(4, starts);
        stop.Cancel();
        await following;
    }

    [Fact]
    public void PastedPicturesStayWhileTheyAreNeeded()
    {
        Pasted.Folder = Directory.CreateTempSubdirectory().FullName;
        string[] names = ["draft.png", "queued.png", "sent.png"];
        foreach (var name in names) File.WriteAllText(Path.Combine(Pasted.Folder, name), "");
        model.Draft.Add([Path.Combine(Pasted.Folder, "draft.png")]);
        var transfer = Load("busy").Transfers[0] with { Direction = Direction.Send, CanRetry = false };
        Pasted.Clean(
            [transfer with { Status = Status.Queued, Items = ["queued.png"] }, transfer with { Status = Status.Completed, Items = ["sent.png"] }],
            model.Draft);
        Assert.Equal(["draft.png", "queued.png"], Directory.GetFiles(Pasted.Folder).Select(Path.GetFileName).Order());
        Directory.Delete(Pasted.Folder, recursive: true);
    }

    [Fact]
    public void NewsComeOnce()
    {
        List<News> news = [];
        model.HasNews += news.Add;
        var questions = Load("questions");
        model.Show(questions with { Approvals = [] }, isFirst: true);
        Assert.Empty(news[0].Ended);

        var failed = questions.Transfers[0] with { Id = "new", Status = Status.Failed };
        model.Show(questions with { Transfers = [failed, .. questions.Transfers] });
        Assert.Equal(questions.Approvals.Count, news[1].Questions.Count);
        Assert.Equal(["new"], news[1].Ended.Select(row => row.Id));

        model.Show(questions with { Approvals = [], Transfers = [failed, .. questions.Transfers] });
        Assert.Equal(questions.Approvals.Select(approval => approval.Id), news[2].Settled);
        Assert.Empty(news[2].Ended);
    }

    [Fact]
    public async Task WhatCouldNotBeSentStaysInTheDraft()
    {
        model.Show(Load("normal"));
        var file = Path.GetFullPath("report.pdf");
        model.Draft.Add([file]);
        model.Draft.Message = "hello";
        engine.Reply = request => request.Contains("send_text")
            ? """{"error":{"code":"text_too_long","detail":"raw words of the engine"}}""" : """{"ok":{"id":"1"}}""";

        var answers = new TaskCompletionSource();
        engine.Answers = answers.Task;
        var sent = model.SendDraft();
        model.Draft.Message = "newer";
        answers.SetResult();
        await sent;
        Assert.Empty(model.Draft.Files);
        Assert.Equal("hello\nnewer", model.Draft.Message);
        Assert.Equal(Words.ErrorTextTooLong, model.Failure);
        Assert.Equal(["send", "send_text"], engine.Requests.Select(request => JsonDocument.Parse(request).RootElement.GetProperty("method").GetString()));
    }

    [Fact]
    public async Task LinesEndTheSameWayEverywhere()
    {
        model.Show(Load("normal"));
        model.Draft.Message = "one\rtwo\r\nthree\nfour\r";
        await model.SendDraft();
        Assert.Equal("one\ntwo\nthree\nfour", JsonDocument.Parse(engine.Requests[0]).RootElement.GetProperty("params").GetProperty("text").GetString());
    }

    [Fact]
    public async Task AgreeingToPairLeadsToItsOutcome()
    {
        var state = Load("questions");
        var question = state.Approvals.First(approval => approval.Kind == ApprovalKind.Pairing);
        var began = 0;
        model.PairingBegan += () => began++;
        model.Show(state with { Pairing = new(null, new("before", null, PairingStatus.Paired, null)) });

        await model.Answer(state.Approvals.First(approval => approval.Kind == ApprovalKind.Files).Id, accept: true);
        await model.Answer(question.Id, accept: true);
        Assert.Equal(["answer", "pair_cancel", "answer"], engine.Requests.Select(request => JsonDocument.Parse(request).RootElement.GetProperty("method").GetString()));
        Assert.Null(model.Pairing);
        Assert.Equal(0, began);

        model.Show(state with { Pairing = new(null, new("now", null, PairingStatus.Waiting, null)) });
        model.Show(state with { Pairing = new(null, new("now", null, PairingStatus.Paired, null)) });
        Assert.Equal(1, began);
    }

    [Theory]
    [InlineData("""{"ok":{"version":"9.9.9","devices":7}}""", "9.9.9")]
    [InlineData("""{"ok":{"version":7}}""", null)]
    [InlineData("""{"ok":[]}""", null)]
    [InlineData("""{"ok":{}}""", null)]
    [InlineData("[]", null)]
    [InlineData("hello", null)]
    public async Task AnotherVersionIsRecognizedWhateverItSays(string reply, string? version)
    {
        engine.Reply = _ => reply;
        if (version is null) await Assert.ThrowsAsync<EngineException>(() => engine.Version(CancellationToken.None));
        else
        {
            Assert.Equal(version, await engine.Version(CancellationToken.None));
            await Assert.ThrowsAsync<EngineException>(() => engine.Call("snapshot", null, Json.Default.Snapshot, CancellationToken.None));
        }
    }

    [Fact]
    public void LinksFromOtherProgramsOnlyOfferToPair()
    {
        Assert.Equal("nearlane://pair?x=1", model.Open(["nearlane://pair?x=1"]));
        Assert.Empty(engine.Requests);
        Assert.False(model.Draft.CanSend);
    }

    [Fact]
    public async Task AnOlderServiceHangsUp()
    {
        var error = await Assert.ThrowsAsync<EngineException>(() => new Deaf().ExchangeLine([], CancellationToken.None));
        Assert.Equal("version_mismatch", error.Error.Code);
    }

    /// Takes everything and says nothing.
    sealed class Deaf : MemoryStream
    {
        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancel = default) => ValueTask.FromResult(0);
    }
}
