"use strict";

const path = require("path");
const { createApi } = require("./api");
const { createBridge } = require("./bridge");

const { version } = require("./package.json");

const MCP_SCRIPT = path.join(__dirname, "mcp.js");

function setupAiTools(vscode, context, host, home) {
    const api = createApi(vscode, host);
    const bridge = createBridge({ vscode, methods: api.methods, home });
    const definitionsChanged = new vscode.EventEmitter();
    const configuration = () => vscode.workspace.getConfiguration("dungeon");

    let applying = Promise.resolve();

    function apply() {
        applying = applying.then(applyNow);
        return applying;
    }

    async function applyNow() {
        if (configuration().get("aiTools.enabled", false)) {
            try {
                await bridge.start();
            } catch (error) {
                vscode.window.showErrorMessage(`Could not start the Dungeon AI tools: ${error.message}`);
            }
        } else {
            bridge.stop();
        }
        definitionsChanged.fire();
    }

    function setEnabled(value) {
        return configuration().update("aiTools.enabled", value, vscode.ConfigurationTarget.Global);
    }

    context.subscriptions.push(
        { dispose: () => { bridge.stop(); api.dispose(); } },
        definitionsChanged,
        vscode.commands.registerCommand("dungeon.enableAiTools", () => setEnabled(true)),
        vscode.commands.registerCommand("dungeon.disableAiTools", () => setEnabled(false)),
        vscode.commands.registerCommand("dungeon.copyMcpConfiguration", async () => {
            const json = JSON.stringify({ mcpServers: { dungeon: { command: "node", args: [MCP_SCRIPT] } } }, null, 2);
            await vscode.env.clipboard.writeText(json);
            vscode.window.showInformationMessage("Dungeon MCP configuration copied to the clipboard.");
        }),
        vscode.workspace.onDidChangeConfiguration((event) => {
            if (event.affectsConfiguration("dungeon.aiTools.enabled")) {
                apply();
            }
        }),
        vscode.workspace.onDidChangeWorkspaceFolders(() => bridge.refresh()),
        vscode.workspace.onDidGrantWorkspaceTrust(apply)
    );

    if (vscode.lm && vscode.lm.registerMcpServerDefinitionProvider && vscode.McpStdioServerDefinition) {
        context.subscriptions.push(
            vscode.lm.registerMcpServerDefinitionProvider("dungeon.mcp", {
                onDidChangeMcpServerDefinitions: definitionsChanged.event,
                provideMcpServerDefinitions: () => (bridge.running
                    ? [new vscode.McpStdioServerDefinition("Dungeon", "node", [MCP_SCRIPT], {}, version)]
                    : [])
            })
        );
    }

    return apply();
}

module.exports = { setupAiTools };
