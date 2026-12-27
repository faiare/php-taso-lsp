//! 標準入出力で話す言語サーバー。
//!
//! 状態を変えるのはメインループだけで、入力と裏の仕事の結果を 1 本の列（[`Event`]）で受け取る。
//! 要求には、その時点の写し（[`Snapshot`]）を渡し、専用のスレッドで答えを作る。

mod actions;
mod completion;
mod diagnostics;
mod documentation;
mod folders;
mod formatting;
mod hints;
mod implementation;
mod moved;
mod php_files;
mod pointed;
mod query;
mod search;
mod symbols;
mod tokens;
mod uri;
mod writer;

use std::collections::{BTreeMap, HashSet};
use std::io::{self, BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use lsp_server::{ErrorCode, Message, Notification, Request, RequestId, Response, ResponseError};
use lsp_types::notification::{
    Cancel, DidChangeTextDocument, DidChangeWatchedFiles, DidChangeWorkspaceFolders,
    DidCloseTextDocument, DidOpenTextDocument, Exit, Initialized, Notification as _, Progress,
    ShowMessage,
};
use lsp_types::request::{
    CodeActionRequest, Completion, DocumentDiagnosticRequest, DocumentHighlightRequest,
    DocumentSymbolRequest, Formatting, GotoDefinition, GotoImplementation, HoverRequest,
    Initialize, InlayHintRefreshRequest, InlayHintRequest, PrepareRenameRequest, RangeFormatting,
    References, RegisterCapability, Rename, Request as _, ResolveCompletionItem,
    SemanticTokensFullRequest, SemanticTokensRangeRequest, SemanticTokensRefresh, Shutdown,
    SignatureHelpRequest, WillRenameFiles, WorkDoneProgressCreate, WorkspaceDiagnosticRefresh,
    WorkspaceSymbolRequest,
};
use lsp_types::{
    CompletionOptions, DiagnosticOptions, DiagnosticServerCapabilities,
    DidChangeWatchedFilesRegistrationOptions, FileSystemWatcher, GlobPattern,
    HoverProviderCapability, ImplementationProviderCapability, InitializeResult, MessageType,
    NumberOrString, OneOf, Position, ProgressParams, ProgressParamsValue, Registration,
    RegistrationParams, RenameOptions, ServerCapabilities, ServerInfo, ShowMessageParams,
    SignatureHelpOptions, TextDocumentPositionParams, TextDocumentSyncCapability,
    TextDocumentSyncKind, TextDocumentSyncOptions, Uri, VersionedTextDocumentIdentifier, WatchKind,
    WorkDoneProgress, WorkDoneProgressBegin, WorkDoneProgressCreateParams, WorkDoneProgressEnd,
    WorkDoneProgressOptions, WorkDoneProgressReport, WorkspaceServerCapabilities,
};
use rayon::{ThreadPool, ThreadPoolBuilder};
use serde_json::{Value, json};
use taso_lsp_base::text::Text;
use taso_lsp_base::transport::{self, Incoming, Marked};

use crate::index::{FileSummary, Index};
use crate::locale::{Locale, localized};
use crate::project::{
    index_files, source_files_in, source_files_under, summarize_file, summarize_files,
};
use query::{Answer, Client, Document, Kind, Query, Snapshot};

/// 深く入れ子になった式に備える。あふれるとプロセスごと落ちる。実際のメモリは、使った分だけ要る。
const STACK: usize = 256 << 20;

/// 操作への応答に使うスレッドの数。ホバーと定義を同時に尋ねられても待たせない。
const RESPONDERS: usize = 2;

/// 打つと補完を始める文字。名前の文字は、相手が自分で始める。
const COMPLETION_TRIGGERS: [&str; 9] = [">", ":", "$", "\\", "@", "'", "\"", ".", "-"];

/// 索引が変わったら、相手に尋ね直してもらうもの。相手の宣言（`workspace` の下）と、頼む要求。
const REFRESHED: [(&str, &str); 3] = [
    ("diagnostics", WorkspaceDiagnosticRefresh::METHOD),
    ("semanticTokens", SemanticTokensRefresh::METHOD),
    ("inlayHint", InlayHintRefreshRequest::METHOD),
];

/// 索引作りの進み具合の印。知らせる前の要求の番号にも使う。
const INDEXING: &str = "php-taso-lsp/indexing";

/// ファイルの変更を知らせてもらう登録の印。登録の要求の番号にも使う。
const WATCHING: &str = "php-taso-lsp/watching";

/// メインループが受け取るもの。
enum Event {
    Message(Incoming),
    /// 標準入力が閉じた。
    Disconnected,
    /// 索引作りの進み具合（百分率）。
    Indexing(u32),
    Indexed(Box<Index>),
    Reloaded(Vec<Reloaded>),
    Answered {
        ticket: u64,
        answer: Result<Answer, ResponseError>,
    },
}

/// 読み直したパスと、いまそこにあるファイル。
struct Reloaded {
    path: PathBuf,
    files: Vec<(PathBuf, FileSummary)>,
}

/// 標準入出力で、終わるまで話す。
///
/// # Errors
///
/// スレッドを作れないとき。
pub fn run() -> io::Result<ExitCode> {
    let (events, incoming) = channel();
    let (outgoing, messages) = channel::<Message>();
    let received = events.clone();
    thread::Builder::new()
        .name("reader".into())
        .spawn(move || read(&mut BufReader::new(io::stdin()), &received))?;
    let writer = thread::Builder::new()
        .name("writer".into())
        .spawn(move || {
            let mut output = io::stdout().lock();
            messages
                .into_iter()
                .try_for_each(|message| message.write(&mut output))
        })?;
    let main = thread::Builder::new()
        .name("main loop".into())
        .stack_size(STACK)
        .spawn(move || serve(events, &incoming, outgoing))?;
    let code = main
        .join()
        .map_err(|_| io::Error::other("the main loop panicked"))??;
    // 残りの応答を書き終えてから終わる。相手が先に閉じていれば、書けなくてよい。
    writer.join().ok();
    Ok(code)
}

/// 入力が閉じるまで読み、最後に必ず [`Event::Disconnected`] を送る。
fn read(input: &mut impl BufRead, events: &Sender<Event>) {
    // 途中で落ちても知らせないと、メインループが、もう来ない入力を待ち続ける。落ちた場所は標準エラーに出る。
    catch_unwind(AssertUnwindSafe(|| read_messages(input, events))).ok();
    events.send(Event::Disconnected).ok();
}

fn read_messages(input: &mut impl BufRead, events: &Sender<Event>) {
    loop {
        match transport::read(input) {
            Ok(Some(incoming)) => {
                if events.send(Event::Message(incoming)).is_err() {
                    return;
                }
            }
            // 壊れたメッセージは飛ばす。番号も読めないので、応えようがない。
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                eprintln!("skipped an unreadable message: {error}");
            }
            Ok(None) | Err(_) => return,
        }
    }
}

fn serve(
    events: Sender<Event>,
    incoming: &Receiver<Event>,
    outgoing: Sender<Message>,
) -> io::Result<ExitCode> {
    let Some((id, params)) = await_initialize(incoming, &outgoing) else {
        return Ok(ExitCode::FAILURE);
    };
    let mut server = Server::new(&params, events, outgoing)?;
    let result = serde_json::to_value(server.initialize_result())?;
    server.respond(id, Ok(result));
    server.start_indexing();
    for event in incoming {
        if let Some(code) = server.handle(event) {
            return Ok(code);
        }
    }
    Ok(ExitCode::FAILURE)
}

/// `initialize` を待つ。その前に終わったら `None`。
///
/// パラメーターは、届いたままの形で返す。`lsp-types` は 3.17 までで、3.18 の値を断ってしまう。使わない
/// 項目のために話を始められなくならないよう、要るものだけを読む。
fn await_initialize(
    incoming: &Receiver<Event>,
    outgoing: &Sender<Message>,
) -> Option<(RequestId, Value)> {
    for event in incoming {
        let event = match event {
            Event::Message(incoming) => incoming.message,
            Event::Disconnected => break,
            _ => continue,
        };
        let (id, code, message) = match event {
            Message::Request(request) if request.method == Initialize::METHOD => {
                if request.params["capabilities"].is_object() {
                    return Some((request.id, request.params));
                }
                let message = localized!(
                    query::locale(&request.params),
                    "`capabilities` is missing",
                    "capabilities がない"
                );
                (request.id, ErrorCode::InvalidParams, message)
            }
            Message::Request(request) => (
                request.id,
                ErrorCode::ServerNotInitialized,
                // 相手の言語は、まだ分からない。
                "The server is not initialized".into(),
            ),
            Message::Notification(sent) if sent.method == Exit::METHOD => break,
            _ => continue,
        };
        let response = Response::new_err(id, code as i32, message);
        outgoing.send(response.into()).ok();
    }
    None
}

/// まだ応えていない要求。
struct Pending {
    id: RequestId,
    query: Query,
    /// 届いた時点で知らされていた、ファイルの変更の回。
    needs: u64,
    /// 答えを作り始めたときの状態の版。待っていれば `None`。
    revision: Option<u64>,
    cancelled: Arc<AtomicBool>,
}

/// 答えを尋ね直すように頼むこと。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Refreshing {
    /// 相手が受け付けない。
    Off,
    Idle,
    /// 相手の答えを待っている。
    Asked,
    /// 待つ間に、また索引が変わった。答えが届いたら、もう 1 度頼む。
    Outdated,
}

/// 索引作りの進み具合を、相手に見せてよいか。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reporting {
    /// 知らせないか、もう終わった。
    Off,
    /// 相手の了承を待っている。
    Asked,
    Begun,
}

struct Server {
    client: Client,
    events: Sender<Event>,
    outgoing: Sender<Message>,
    responders: ThreadPool,
    /// 参照の検索。長くかかっても、ほかの応答と、ファイルの読み直しを待たせない。
    searchers: ThreadPool,
    background: ThreadPool,

    snapshot: Snapshot,
    /// `snapshot` が変わるたびに増やす。
    revision: u64,

    /// 届いた順の番号で引く。待っていた要求には、この順で取りかかる。
    requests: BTreeMap<u64, Pending>,
    next_ticket: u64,

    /// ディスクから読む回。最初の索引作りが 1 回目。
    received: u64,
    applied: u64,
    /// 読んでいる回。1 度に 1 つずつ読み、古い内容で上書きしない。
    reading: Option<u64>,
    /// 次の回で読み直すパス。
    changed: Vec<PathBuf>,

    /// 知らせてほしいファイルの登録を、相手が受け付けるか。
    registers_watchers: bool,
    /// 作業フォルダーを、相手が扱うか。
    has_folders: bool,
    shows_progress: bool,
    reporting: Reporting,
    /// [`REFRESHED`] のそれぞれ。
    refreshing: [Refreshing; REFRESHED.len()],
    shut_down: bool,
}

impl Server {
    fn new(params: &Value, events: Sender<Event>, outgoing: Sender<Message>) -> io::Result<Self> {
        let capabilities = &params["capabilities"];
        let workspace = &capabilities["workspace"];
        Ok(Self {
            client: Client::new(params),
            events,
            outgoing,
            responders: pool("responder", RESPONDERS)?,
            // 0 は、CPU の数だけ。
            searchers: pool("searcher", 0)?,
            background: pool("background", 0)?,
            snapshot: Snapshot {
                folders: folders::initial(params),
                ..Snapshot::default()
            },
            revision: 0,
            requests: BTreeMap::new(),
            next_ticket: 0,
            received: 0,
            applied: 0,
            reading: None,
            changed: Vec::new(),
            registers_watchers: workspace["didChangeWatchedFiles"]["dynamicRegistration"] == true,
            has_folders: workspace["workspaceFolders"] == true,
            shows_progress: capabilities["window"]["workDoneProgress"] == true,
            reporting: Reporting::Off,
            refreshing: REFRESHED.map(|(feature, _)| {
                if workspace[feature]["refreshSupport"] == true {
                    Refreshing::Idle
                } else {
                    Refreshing::Off
                }
            }),
            shut_down: false,
        })
    }

    fn initialize_result(&self) -> InitializeResult {
        InitializeResult {
            capabilities: ServerCapabilities {
                position_encoding: Some(self.client.encoding.kind()),
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::INCREMENTAL),
                        ..TextDocumentSyncOptions::default()
                    },
                )),
                definition_provider: Some(OneOf::Left(true)),
                implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                completion_provider: Some(CompletionOptions {
                    resolve_provider: Some(true),
                    trigger_characters: Some(characters(&COMPLETION_TRIGGERS)),
                    ..CompletionOptions::default()
                }),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(characters(&["(", ","])),
                    ..SignatureHelpOptions::default()
                }),
                diagnostic_provider: Some(DiagnosticServerCapabilities::Options(
                    DiagnosticOptions {
                        // 宣言を直すと、それを使うファイルの誤りも変わる。
                        inter_file_dependencies: true,
                        ..DiagnosticOptions::default()
                    },
                )),
                code_action_provider: actions::capabilities(self.client),
                semantic_tokens_provider: self.client.legend.map(|legend| legend.capabilities()),
                inlay_hint_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                document_highlight_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                document_formatting_provider: Some(OneOf::Left(true)),
                document_range_formatting_provider: Some(OneOf::Left(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                // 相手が使わないなら、`prepareRename` のことは書けない。
                rename_provider: Some(if self.client.prepares_rename {
                    OneOf::Right(RenameOptions {
                        prepare_provider: Some(true),
                        work_done_progress_options: WorkDoneProgressOptions::default(),
                    })
                } else {
                    OneOf::Left(true)
                }),
                workspace: Some(WorkspaceServerCapabilities {
                    workspace_folders: folders::capabilities(self.has_folders),
                    file_operations: Some(moved::capabilities()),
                }),
                ..ServerCapabilities::default()
            },
            server_info: Some(ServerInfo {
                name: env!("CARGO_PKG_NAME").into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
        }
    }

    /// 起きたことを 1 つ扱う。終わるときは、終了コードを返す。
    fn handle(&mut self, event: Event) -> Option<ExitCode> {
        match event {
            Event::Message(Incoming { message, marked }) => match message {
                Message::Request(request) => self.request(request),
                Message::Notification(sent) if sent.method == Exit::METHOD => {
                    return Some(self.exit_code());
                }
                Message::Notification(sent) => self.notified(sent, &marked),
                Message::Response(response) => self.answered_by_client(&response),
            },
            Event::Disconnected => return Some(self.exit_code()),
            Event::Indexing(percentage) => {
                if self.reporting == Reporting::Begun {
                    self.report(WorkDoneProgress::Report(WorkDoneProgressReport {
                        percentage: Some(percentage),
                        ..WorkDoneProgressReport::default()
                    }));
                }
            }
            Event::Indexed(index) => self.indexed(*index),
            Event::Reloaded(reloaded) => self.reloaded(reloaded),
            Event::Answered { ticket, answer } => self.answered(ticket, answer),
        }
        None
    }

    fn exit_code(&self) -> ExitCode {
        if self.shut_down {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    fn send(&self, message: impl Into<Message>) {
        // 相手が閉じていれば、まもなく `Disconnected` が届く。
        self.outgoing.send(message.into()).ok();
    }

    fn respond(&self, id: RequestId, response_result: Result<Value, ResponseError>) {
        self.send(Response {
            id,
            response_result,
        });
    }

    // 要求。

    fn request(&mut self, request: Request) {
        let id = request.id;
        if self.shut_down {
            let message = localized!(
                self.client.locale,
                "The server is shutting down",
                "shutdown の後の要求"
            );
            let error = error(ErrorCode::InvalidRequest, &message);
            return self.respond(id, Err(error));
        }
        let asked = match request.method.as_str() {
            GotoDefinition::METHOD => params::<GotoDefinition>(request.params)
                .map(|params| (Kind::Definition, params.text_document_position_params)),
            GotoImplementation::METHOD => params::<GotoImplementation>(request.params)
                .map(|params| (Kind::Implementation, params.text_document_position_params)),
            HoverRequest::METHOD => params::<HoverRequest>(request.params)
                .map(|params| (Kind::Hover, params.text_document_position_params)),
            DocumentHighlightRequest::METHOD => params::<DocumentHighlightRequest>(request.params)
                .map(|params| (Kind::Highlight, params.text_document_position_params)),
            References::METHOD => params::<References>(request.params).map(|params| {
                let include_declaration = params.context.include_declaration;
                let kind = Kind::References {
                    include_declaration,
                };
                (kind, params.text_document_position)
            }),
            PrepareRenameRequest::METHOD => {
                params::<PrepareRenameRequest>(request.params).map(|at| (Kind::PrepareRename, at))
            }
            Rename::METHOD => params::<Rename>(request.params)
                .map(|params| (Kind::Rename(params.new_name), params.text_document_position)),
            Completion::METHOD => params::<Completion>(request.params).map(|params| {
                let typed = params.context.and_then(|context| context.trigger_character);
                let typed = typed.and_then(|typed| typed.chars().next());
                (Kind::Completion { typed }, params.text_document_position)
            }),
            SignatureHelpRequest::METHOD => params::<SignatureHelpRequest>(request.params)
                .map(|params| (Kind::Signature, params.text_document_position_params)),
            ResolveCompletionItem::METHOD => {
                let item = request.params;
                if item["label"].is_string() {
                    self.start(id, Kind::Resolve(item), PathBuf::new(), Position::default());
                } else {
                    let message =
                        localized!(self.client.locale, "`label` is missing", "label がない");
                    let error = error(ErrorCode::InvalidParams, &message);
                    self.respond(id, Err(error));
                }
                return;
            }
            DocumentDiagnosticRequest::METHOD => {
                match params::<DocumentDiagnosticRequest>(request.params) {
                    Ok(params) => match self.snapshot.path(&params.text_document.uri) {
                        Some(path) => self.start(id, Kind::Diagnostics, path, Position::default()),
                        // 扱わない文書。`null` では応えられない。
                        None => self.respond(id, Ok(diagnostics::full(&[]))),
                    },
                    Err(error) => self.respond(id, Err(error)),
                }
                return;
            }
            CodeActionRequest::METHOD if self.client.code_actions => {
                match actions::Asked::read(&request.params) {
                    Ok((uri, asked)) => match self.snapshot.path(&uri) {
                        Some(path) => {
                            let start = asked.range.start;
                            self.start(id, Kind::Actions(asked), path, start);
                        }
                        None => self.respond(id, Ok(Value::Null)),
                    },
                    Err(cause) => {
                        let error = error(ErrorCode::InvalidParams, &cause.to_string());
                        self.respond(id, Err(error));
                    }
                }
                return;
            }
            DocumentSymbolRequest::METHOD => {
                params::<DocumentSymbolRequest>(request.params).map(|params| {
                    let start = Position::default();
                    let at = TextDocumentPositionParams::new(params.text_document, start);
                    (Kind::Outline, at)
                })
            }
            Formatting::METHOD => params::<Formatting>(request.params).map(|params| {
                let at = TextDocumentPositionParams::new(params.text_document, Position::default());
                (Kind::Format(None, params.options), at)
            }),
            RangeFormatting::METHOD => params::<RangeFormatting>(request.params).map(|params| {
                let at = TextDocumentPositionParams::new(params.text_document, Position::default());
                (Kind::Format(Some(params.range), params.options), at)
            }),
            SemanticTokensFullRequest::METHOD if self.client.legend.is_some() => {
                params::<SemanticTokensFullRequest>(request.params).map(|params| {
                    let start = Position::default();
                    let at = TextDocumentPositionParams::new(params.text_document, start);
                    (Kind::Tokens(None), at)
                })
            }
            SemanticTokensRangeRequest::METHOD if self.client.legend.is_some() => {
                params::<SemanticTokensRangeRequest>(request.params).map(|params| {
                    let start = Position::default();
                    let at = TextDocumentPositionParams::new(params.text_document, start);
                    (Kind::Tokens(Some(params.range)), at)
                })
            }
            InlayHintRequest::METHOD => params::<InlayHintRequest>(request.params).map(|params| {
                let start = Position::default();
                let at = TextDocumentPositionParams::new(params.text_document, start);
                (Kind::Hints(params.range), at)
            }),
            WorkspaceSymbolRequest::METHOD => {
                match params::<WorkspaceSymbolRequest>(request.params) {
                    Ok(params) => {
                        let kind = Kind::Symbols(params.query);
                        self.start(id, kind, PathBuf::new(), Position::default());
                    }
                    Err(error) => self.respond(id, Err(error)),
                }
                return;
            }
            WillRenameFiles::METHOD => {
                match params::<WillRenameFiles>(request.params) {
                    Ok(params) => {
                        let kind = Kind::WillRename(moved::paths(&params.files));
                        self.start(id, kind, PathBuf::new(), Position::default());
                    }
                    Err(error) => self.respond(id, Err(error)),
                }
                return;
            }
            Initialize::METHOD => Err(error(
                ErrorCode::InvalidRequest,
                &localized!(
                    self.client.locale,
                    "`initialize` can be sent only once",
                    "initialize は 1 度だけ送れる"
                ),
            )),
            Shutdown::METHOD => {
                self.shut_down = true;
                return self.respond(id, Ok(Value::Null));
            }
            method => Err(error(
                ErrorCode::MethodNotFound,
                &localized!(
                    self.client.locale,
                    "Unsupported request: {method}",
                    "扱わない要求: {method}"
                ),
            )),
        };
        match asked {
            Ok((kind, at)) => self.ask(id, kind, &at),
            Err(error) => self.respond(id, Err(error)),
        }
    }

    fn ask(&mut self, id: RequestId, kind: Kind, at: &TextDocumentPositionParams) {
        let Some(path) = self.snapshot.path(&at.text_document.uri) else {
            // 扱わない文書。
            return self.respond(id, Ok(Value::Null));
        };
        self.start(id, kind, path, at.position);
    }

    fn start(&mut self, id: RequestId, kind: Kind, path: PathBuf, position: Position) {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.requests.insert(
            ticket,
            Pending {
                id,
                query: Query {
                    kind,
                    path,
                    position,
                },
                needs: self.received,
                revision: None,
                cancelled: Arc::default(),
            },
        );
        self.start_ready();
    }

    /// 待っていた変更が索引に入った要求の、答えを作り始める。
    fn start_ready(&mut self) {
        for (ticket, request) in &mut self.requests {
            if request.revision.is_some() || request.needs > self.applied {
                continue;
            }
            request.revision = Some(self.revision);
            let ticket = *ticket;
            let query = request.query.clone();
            let cancelled = request.cancelled.clone();
            let snapshot = self.snapshot.clone();
            let client = self.client;
            let events = self.events.clone();
            let pool = if query.kind.is_slow() {
                &self.searchers
            } else {
                &self.responders
            };
            pool.spawn(move || {
                let answer = guarded(client.locale, || {
                    query.answer(&snapshot, client, &cancelled)
                });
                // 写しを先に手放し、メインループが索引を複製せずに書き換えられるようにする。
                drop(snapshot);
                if let Some(answer) = answer.transpose() {
                    let answer = answer.flatten();
                    events.send(Event::Answered { ticket, answer }).ok();
                }
            });
        }
    }

    fn answered(&mut self, ticket: u64, answer: Result<Answer, ResponseError>) {
        // 取り消したか、内容が変わったもの。応え終えている。
        let Some(request) = self.requests.get_mut(&ticket) else {
            return;
        };
        if request.revision != Some(self.revision) {
            // ほかのファイルが変わった。尋ねられた位置は変わらないので、作り直す。
            request.revision = None;
            return self.start_ready();
        }
        if let Some(request) = self.requests.remove(&ticket) {
            let answer = answer.map(|Answer { value, notice }| {
                if let Some(message) = notice {
                    self.send(Notification::new(
                        ShowMessage::METHOD.into(),
                        ShowMessageParams {
                            typ: MessageType::WARNING,
                            message,
                        },
                    ));
                }
                value
            });
            self.respond(request.id, answer);
        }
    }

    /// `matches` に当たる要求をやめ、`code` で応える。
    fn abandon(&mut self, code: ErrorCode, message: &str, matches: impl Fn(&Pending) -> bool) {
        let abandoned: Vec<Pending> = self
            .requests
            .extract_if(.., |_, request| matches(request))
            .map(|(_, request)| request)
            .collect();
        for request in abandoned {
            request.cancelled.store(true, Ordering::Relaxed);
            self.respond(request.id, Err(error(code, message)));
        }
    }

    // 知らせ。

    fn notified(&mut self, sent: Notification, marked: &Marked) {
        let method = sent.method.clone();
        if let Err(error) = self.notification(sent, marked) {
            eprintln!("cannot read {method}: {error}");
        }
    }

    fn notification(&mut self, sent: Notification, marked: &Marked) -> serde_json::Result<()> {
        fn params<N: lsp_types::notification::Notification>(
            sent: Notification,
        ) -> serde_json::Result<N::Params> {
            serde_json::from_value(sent.params)
        }

        match sent.method.as_str() {
            Initialized::METHOD => {
                self.ask_to_watch();
                self.ask_to_report();
            }
            Cancel::METHOD => {
                let id = match params::<Cancel>(sent)?.id {
                    NumberOrString::Number(id) => id.into(),
                    NumberOrString::String(id) => id.into(),
                };
                let message = localized!(self.client.locale, "Cancelled", "取り消された");
                self.abandon(ErrorCode::RequestCanceled, &message, |request| {
                    request.id == id
                });
            }
            DidOpenTextDocument::METHOD => {
                let document = params::<DidOpenTextDocument>(sent)?.text_document;
                let path = uri::opened(&document.uri, &document.language_id);
                let edit = |_: Option<&Text>| Some(Text::open(document.text, marked));
                self.edit(path, &document.uri, document.version, edit);
            }
            DidChangeTextDocument::METHOD => {
                let params = params::<DidChangeTextDocument>(sent)?;
                let encoding = self.client.encoding;
                let VersionedTextDocumentIdentifier { uri, version } = &params.text_document;
                self.edit(self.snapshot.path(uri), uri, *version, |before| {
                    let mut text = before?.clone();
                    text.apply(encoding, &params.content_changes, marked);
                    Some(text)
                });
            }
            DidCloseTextDocument::METHOD => {
                let uri = params::<DidCloseTextDocument>(sent)?.text_document.uri;
                if let Some(path) = self.snapshot.path(&uri)
                    && Arc::make_mut(&mut self.snapshot.documents)
                        .remove(&path)
                        .is_some()
                {
                    self.content_changed(&path);
                    self.reload([path]);
                }
            }
            DidChangeWatchedFiles::METHOD => {
                let changes = params::<DidChangeWatchedFiles>(sent)?.changes;
                self.reload(
                    changes
                        .iter()
                        .filter_map(|change| uri::to_path(&change.uri)),
                );
            }
            DidChangeWorkspaceFolders::METHOD => {
                let event = params::<DidChangeWorkspaceFolders>(sent)?.event;
                self.change_folders(
                    &folders::paths(&event.removed),
                    &folders::paths(&event.added),
                );
            }
            _ => {}
        }
        Ok(())
    }

    /// 開いている文書 `path` の内容を、`edit` の返すものにする。`path` がなければ、扱わない文書。
    fn edit(
        &mut self,
        path: Option<PathBuf>,
        uri: &Uri,
        version: i32,
        edit: impl FnOnce(Option<&Text>) -> Option<Text>,
    ) {
        let Some(path) = path else {
            return;
        };
        let before = self.snapshot.documents.get(&path);
        let before = before.map(|document| &*document.text);
        let Some(text) = edit(before) else {
            return;
        };
        // Taso Code は、索引ができると全体を送り直してくる。答えを作っている要求を捨てない。
        if before == Some(&text) {
            return;
        }
        let document = Document {
            uri: uri.clone(),
            version,
            text: Arc::new(text),
        };
        // 標準の宣言は、もう索引にある。
        if !php_files::contains(&path) {
            Arc::make_mut(&mut self.snapshot.index).set(path.clone(), summary(&path, &document));
        }
        Arc::make_mut(&mut self.snapshot.documents).insert(path.clone(), document);
        self.content_changed(&path);
    }

    /// 開いているファイルの内容が変わった。前の内容の位置を尋ねた要求には、もう答えられない。
    ///
    /// 診断・アウトライン・全体の色分けは位置を尋ねないので、いまの内容で作り直す。範囲の色分けと、コードの間に
    /// 見せるものは、前の内容の行と列で範囲を尋ねているので、作り直さない。
    fn content_changed(&mut self, path: &Path) {
        self.revision += 1;
        let message = localized!(self.client.locale, "Content modified", "内容が変わった");
        self.abandon(ErrorCode::ContentModified, &message, |request| {
            request.query.path == path
                && !matches!(
                    request.query.kind,
                    Kind::Diagnostics | Kind::Outline | Kind::Tokens(None)
                )
        });
    }

    // ディスクの内容。

    fn start_indexing(&mut self) {
        let folders = self.snapshot.folders.clone();
        self.received += 1;
        self.reading = Some(self.received);
        let events = self.events.clone();
        self.background.spawn(move || {
            // 作業フォルダーがなくても、PHP の標準の宣言は要る。
            let files = source_files_in(&folders);
            let total = files.len();
            let done = AtomicUsize::new(0);
            let index = index_files(files, || {
                let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                // 1 割ごとに知らせる。
                let tenths = done * 10 / total;
                if tenths > (done - 1) * 10 / total
                    && let Ok(tenths) = u32::try_from(tenths)
                {
                    events.send(Event::Indexing(tenths * 10)).ok();
                }
            });
            events.send(Event::Indexed(Box::new(index))).ok();
        });
    }

    fn indexed(&mut self, mut index: Index) {
        for (path, document) in &*self.snapshot.documents {
            if !php_files::contains(path) {
                index.set(path.clone(), summary(path, document));
            }
        }
        self.snapshot.index = Arc::new(index);
        if self.reporting == Reporting::Begun {
            self.end_report();
        }
        self.finish_reading();
        self.refresh();
    }

    /// 開いたファイルの編集のほかで索引が変わったので、[`REFRESHED`] を尋ね直すように頼む。
    fn refresh(&mut self) {
        (0..REFRESHED.len()).for_each(|at| self.ask_again(at));
    }

    /// `REFRESHED[at]` を尋ね直すように頼む。
    ///
    /// 相手が答えるまでに続けて変わったら、答えの後に 1 度だけ頼む。
    fn ask_again(&mut self, at: usize) {
        match self.refreshing[at] {
            Refreshing::Idle if !self.shut_down => {
                self.refreshing[at] = Refreshing::Asked;
                let (_, method) = REFRESHED[at];
                self.send(Request::new(refresh_id(method), method.into(), ()));
            }
            Refreshing::Asked => self.refreshing[at] = Refreshing::Outdated,
            Refreshing::Off | Refreshing::Idle | Refreshing::Outdated => {}
        }
    }

    /// 索引に関わるファイルの変更を、知らせるように頼む。断られても、開いたファイルの変更は分かる。
    fn ask_to_watch(&self) {
        if !self.registers_watchers {
            return;
        }
        let watcher = |glob: &str, kind| FileSystemWatcher {
            glob_pattern: GlobPattern::String(glob.into()),
            kind,
        };
        let options = DidChangeWatchedFilesRegistrationOptions {
            watchers: vec![
                watcher("**/*.php", None),
                watcher("**/database/schema/*-schema.{sql,dump}", None),
                // ディレクトリごと消えると、中のファイルは知らされないことがある。
                watcher("**", Some(WatchKind::Delete)),
            ],
        };
        self.send(Request::new(
            WATCHING.to_owned().into(),
            RegisterCapability::METHOD.into(),
            RegistrationParams {
                registrations: vec![Registration {
                    id: WATCHING.into(),
                    method: DidChangeWatchedFiles::METHOD.into(),
                    register_options: Some(json!(options)),
                }],
            },
        ));
    }

    /// 作業フォルダーを足し引きし、除いたものと加えたものの下を読み直す。
    fn change_folders(&mut self, removed: &[PathBuf], added: &[PathBuf]) {
        let folders = self.snapshot.folders.changed(removed, added);
        if folders == self.snapshot.folders {
            return;
        }
        self.snapshot.folders = folders;
        self.revision += 1;
        self.reload(removed.iter().chain(added).cloned());
        // 索引が変わらなくても、どのファイルを調べるかは変わる。
        self.refresh();
    }

    /// `paths` をディスクから読み直す。
    fn reload(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let before = self.changed.len();
        self.changed.extend(paths);
        if self.changed.len() > before {
            self.received += 1;
            self.start_reading();
        }
    }

    fn start_reading(&mut self) {
        if self.reading.is_some() || self.changed.is_empty() {
            return;
        }
        self.reading = Some(self.received);
        let changed: HashSet<PathBuf> = self.changed.drain(..).collect();
        let folders = self.snapshot.folders.clone();
        let events = self.events.clone();
        self.background.spawn(move || {
            let reloaded = changed
                .into_iter()
                .map(|path| {
                    // 開いたファイルがプロジェクトの外にあれば、閉じたら索引に残さない。
                    let files = source_files_under(&folders, &path);
                    Reloaded {
                        path,
                        files: summarize_files(files, || {}),
                    }
                })
                .collect();
            events.send(Event::Reloaded(reloaded)).ok();
        });
    }

    fn reloaded(&mut self, reloaded: Vec<Reloaded>) {
        let documents = self.snapshot.documents.clone();
        let index = Arc::make_mut(&mut self.snapshot.index);
        // 索引にない名前は、消えたディレクトリかもしれないので、その下も除く。
        let mut directories = HashSet::new();
        let mut is_changed = false;
        for Reloaded { path, files } in &reloaded {
            if matches!(&files[..], [(file, _)] if file == path) {
                continue;
            }
            if index.file(path).is_none() {
                directories.insert(path.as_path());
            } else if !documents.contains_key(path) {
                index.remove(path);
                is_changed = true;
            }
        }
        if !directories.is_empty() {
            let read = reloaded.iter().flat_map(|reloaded| &reloaded.files);
            let read: HashSet<&Path> = read.map(|(path, _)| path.as_path()).collect();
            let gone: Vec<PathBuf> = index
                .paths()
                .filter(|path| path.ancestors().any(|above| directories.contains(above)))
                .filter(|path| !documents.contains_key(*path) && !read.contains(path))
                .map(Path::to_owned)
                .collect();
            is_changed |= !gone.is_empty();
            for path in gone {
                index.remove(&path);
            }
        }
        for (path, summary) in reloaded.into_iter().flat_map(|reloaded| reloaded.files) {
            if !documents.contains_key(&path) && index.file(&path) != Some(&summary) {
                index.set(path, summary);
                is_changed = true;
            }
        }
        self.finish_reading();
        if is_changed {
            self.refresh();
        }
    }

    fn finish_reading(&mut self) {
        self.revision += 1;
        if let Some(read) = self.reading.take() {
            self.applied = read;
        }
        self.start_reading();
        self.start_ready();
    }

    // 索引作りの進み具合。

    fn ask_to_report(&mut self) {
        if !self.shows_progress {
            return;
        }
        self.reporting = Reporting::Asked;
        self.send(Request::new(
            INDEXING.to_owned().into(),
            WorkDoneProgressCreate::METHOD.into(),
            WorkDoneProgressCreateParams {
                token: NumberOrString::String(INDEXING.into()),
            },
        ));
    }

    fn answered_by_client(&mut self, response: &Response) {
        let mut refreshed = REFRESHED.iter();
        if let Some(at) = refreshed.position(|(_, method)| response.id == refresh_id(method)) {
            let before = self.refreshing[at];
            if matches!(before, Refreshing::Asked | Refreshing::Outdated) {
                self.refreshing[at] = Refreshing::Idle;
            }
            if before == Refreshing::Outdated {
                self.ask_again(at);
            }
            return;
        }
        if self.reporting != Reporting::Asked || response.id != INDEXING.to_owned().into() {
            return;
        }
        if response.response_result.is_err() {
            self.reporting = Reporting::Off;
            return;
        }
        self.reporting = Reporting::Begun;
        self.report(WorkDoneProgress::Begin(WorkDoneProgressBegin {
            title: localized!(
                self.client.locale,
                "Indexing workspace",
                "ワークスペースの索引を作成中"
            ),
            percentage: Some(0),
            ..WorkDoneProgressBegin::default()
        }));
        // 了承より先に、索引ができていた。
        if self.applied > 0 {
            self.end_report();
        }
    }

    fn end_report(&mut self) {
        self.report(WorkDoneProgress::End(WorkDoneProgressEnd::default()));
        self.reporting = Reporting::Off;
    }

    fn report(&self, progress: WorkDoneProgress) {
        self.send(Notification::new(
            Progress::METHOD.into(),
            ProgressParams {
                token: NumberOrString::String(INDEXING.into()),
                value: ProgressParamsValue::WorkDone(progress),
            },
        ));
    }
}

/// 尋ね直すように頼む要求 `method` の番号。
fn refresh_id(method: &str) -> RequestId {
    format!("php-taso-lsp/{method}").into()
}

fn pool(name: &'static str, threads: usize) -> io::Result<ThreadPool> {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(move |number| format!("{name} {number}"))
        .stack_size(STACK)
        .build()
        .map_err(io::Error::other)
}

/// 開いているファイルの宣言。解析が落ちたら、宣言がないものとする。
fn summary(path: &Path, document: &Document) -> FileSummary {
    summarize_file(path, document.text.as_str().as_bytes()).unwrap_or_default()
}

fn error(code: ErrorCode, message: &str) -> ResponseError {
    ResponseError {
        code: code as i32,
        message: message.into(),
        data: None,
    }
}

fn params<R: lsp_types::request::Request>(params: Value) -> Result<R::Params, ResponseError> {
    serde_json::from_value(params)
        .map_err(|cause| error(ErrorCode::InvalidParams, &cause.to_string()))
}

fn characters(characters: &[&str]) -> Vec<String> {
    characters.iter().map(ToString::to_string).collect()
}

/// `work` が落ちても、サーバーを続ける。落ちた場所は標準エラーに出る。
fn guarded<T>(locale: Locale, work: impl FnOnce() -> T) -> Result<T, ResponseError> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| {
        let message = localized!(
            locale,
            "The server crashed while preparing the answer",
            "答えを作る途中で落ちた"
        );
        error(ErrorCode::InternalError, &message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_becomes_an_error_and_the_thread_survives() {
        let (sender, results) = channel();
        let pool = pool("test", 1).unwrap();
        for panics in [true, false] {
            let sender = sender.clone();
            pool.spawn(move || {
                let result = guarded(Locale::default(), || {
                    assert!(!panics, "わざと落とす");
                    1
                });
                sender.send(result.map_err(|error| error.code)).unwrap();
            });
        }
        assert_eq!(
            results.recv().unwrap(),
            Err(ErrorCode::InternalError as i32)
        );
        assert_eq!(results.recv().unwrap(), Ok(1));
    }

    /// 読もうとすると落ちる入力。
    struct Panicking;

    impl io::Read for Panicking {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("わざと落とす");
        }
    }

    impl BufRead for Panicking {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            panic!("わざと落とす");
        }

        fn consume(&mut self, _: usize) {}
    }

    #[test]
    fn a_panic_while_reading_disconnects() {
        let (events, incoming) = channel();
        read(&mut Panicking, &events);
        assert!(matches!(incoming.try_recv(), Ok(Event::Disconnected)));
        assert!(incoming.try_recv().is_err());
    }

    #[test]
    fn requests_waiting_for_the_index_are_answered_in_the_order_they_arrived() {
        let (events, incoming) = channel();
        let (outgoing, _messages) = channel();
        let mut server = Server::new(&json!({"capabilities": {}}), events, outgoing).unwrap();
        // 1 つのスレッドは、渡された順に答える。
        server.responders = pool("test", 1).unwrap();
        // 最初の索引を作っている途中にする。
        server.received = 1;
        server.reading = Some(1);
        let count = 32;
        for id in 0..count {
            let request = Request::new(
                RequestId::from(id),
                DocumentSymbolRequest::METHOD.into(),
                json!({"textDocument": {"uri": "file:///nowhere/a.php"}}),
            );
            server.handle(Event::Message(Incoming {
                message: request.into(),
                marked: Marked::default(),
            }));
        }
        assert!(incoming.try_recv().is_err(), "索引ができる前に答えた");

        server.handle(Event::Indexed(Box::default()));

        let answered: Vec<u64> = (0..count)
            .map(|_| match incoming.recv() {
                Ok(Event::Answered { ticket, .. }) => ticket,
                _ => panic!("答えでないものが届いた"),
            })
            .collect();
        // 番号は、届いた順に 0 から付く。
        assert_eq!(
            answered,
            (0..u64::try_from(count).unwrap()).collect::<Vec<_>>()
        );
    }
}
