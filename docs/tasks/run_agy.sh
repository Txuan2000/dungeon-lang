#!/usr/bin/env bash
# usage: run_agy.sh <task> — sends w1_common.txt + <task>.txt (user-approved) to Antigravity CLI
S="$(cd "$(dirname "$0")" && pwd)"
cd "$S/../.." || exit 1
"${AGY:-agy}" -p "$(cat "$S/w1_common.txt"; echo; cat "$S/$1.txt")" \
  --mode accept-edits --settings '{"toolPermission":"always-proceed","permissions":{"allow":["command(cargo)","command(node)","command(python)","command(ls)","command(cat)","command(head)","command(tail)","command(wc)","command(find)","command(grep)","command(rg)","command(dir)","command(type)","command(Get-ChildItem)","command(Get-Content)","command(Select-String)"],"deny":["command(rm)","command(del)","command(rmdir)","command(rd)","command(Remove-Item)","command(format)","command(curl)","command(wget)","command(Invoke-WebRequest)","command(Invoke-RestMethod)","command(git)","command(ssh)","command(scp)","command(shutdown)","command(reg)","command(Set-ExecutionPolicy)"]}}' > "$S/agy_$1.log" 2>&1
echo "exit=$?" >> "$S/agy_$1.log"
