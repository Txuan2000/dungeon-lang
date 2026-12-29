"use strict";

const path = require("path");
const vscode = require("vscode");
const { serverCommand } = require("./server");
const { setupAiTools } = require("./aiTools");
const {
    CloseAction,
    ErrorAction,
    LanguageClient,
    Trace,
    TransportKind
} = require("vscode-languageclient/node");

let client;
let fileWatcher;

function getServerPath() {
    const configuredPath = vscode.workspace
        .getConfiguration("dungeon")
        .get("serverPath", "dg");

    if (
        !path.isAbsolute(configuredPath) &&
        /[\\/]/.test(configuredPath) &&
        vscode.workspace.workspaceFolders &&
        vscode.workspace.workspaceFolders.length > 0
    ) {
        return path.resolve(
            vscode.workspace.workspaceFolders[0].uri.fsPath,
            configuredPath
        );
    }

    return configuredPath;
}

function getTraceSetting() {
    const setting = vscode.workspace
        .getConfiguration("dungeon")
        .get("trace.server", "off");
    const traceLevels = {
        off: Trace.Off,
        messages: Trace.Messages,
        verbose: Trace.Verbose
    };

    return traceLevels[setting] === undefined
        ? Trace.Off
        : traceLevels[setting];
}

function showStartError(serverPath, error) {
    const detail = error && error.message ? `: ${error.message}` : "";
    vscode.window
        .showErrorMessage(
            `Could not start the Dungeon language server at "${serverPath}"${detail}`,
            "Open Settings"
        )
        .then((choice) => {
            if (choice === "Open Settings") {
                return vscode.commands.executeCommand(
                    "workbench.action.openSettings",
                    "dungeon.serverPath"
                );
            }
        });
}

async function startLanguageClient() {
    if (client) {
        return;
    }

    const serverPath = getServerPath();
    let server;
    try {
        server = serverCommand(serverPath, process.platform, process.env.PATH || "");
    } catch (error) {
        showStartError(serverPath, error);
        return;
    }
    const serverOptions = {
        ...server,
        args: ["lsp"],
        transport: TransportKind.stdio
    };
    const clientOptions = {
        documentSelector: [{ scheme: "file", language: "dungeon" }],
        synchronize: {
            fileEvents: fileWatcher
        },
        errorHandler: {
            error: () => ErrorAction.Continue,
            closed: () => CloseAction.DoNotRestart
        }
    };
    const newClient = new LanguageClient(
        "dungeon",
        "Dungeon Language Server",
        serverOptions,
        clientOptions
    );
    client = newClient;
    newClient.setTrace(getTraceSetting());

    try {
        await newClient.start();
    } catch (error) {
        if (client === newClient) {
            client = undefined;
        }
        showStartError(serverPath, error);
    }
}

async function restartLanguageClient() {
    if (client) {
        const currentClient = client;
        client = undefined;
        await currentClient.stop();
    }

    await startLanguageClient();
}

function activate(context) {
    fileWatcher = vscode.workspace.createFileSystemWatcher("**/*.{dg,dng}");
    context.subscriptions.push(
        fileWatcher,
        vscode.commands.registerCommand(
            "dungeon.restartServer",
            restartLanguageClient
        ),
        vscode.workspace.onDidChangeConfiguration((event) => {
            if (event.affectsConfiguration("dungeon.trace.server") && client) {
                client.setTrace(getTraceSetting());
            }
        })
    );

    setupAiTools(vscode, context, {
        serverCommand,
        getServerPath,
        languageServerState: () => (client ? { 1: "stopped", 2: "running", 3: "starting" }[client.state] : "not started")
    });

    return startLanguageClient();
}

function deactivate() {
    if (!client) {
        return undefined;
    }

    const currentClient = client;
    client = undefined;
    return currentClient.stop();
}

module.exports = {
    activate,
    deactivate
};
