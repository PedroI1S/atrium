# Pedro: o que falta para o gate do M1

> **Estado (2026-12-10, orquestrador do rodrigo): final.** O retrabalho do gate está todo no `dev` (`3717566`). A revisão de segurança da rodada 4 (`reviews/M1-gate-r4-sol.md`) **aprovou com condições, sem nenhum achado novo**. A revisão de arquitetura da rodada 3 (Astra) também aprovou com condições. As condições que sobram são todas suas e estão abaixo.

O gate do M1 precisa de três coisas que só você pode fazer:
- as rodadas no macOS (seção 2);
- confirmar as decisões de segurança tomadas desde a D-218 (seção 3);
- assinar a passagem de `dev` para `main` (seção 4).

Tudo o que dava para fazer no Linux está feito: verificação completa, revisões cruzadas e retrabalho. As revisões estão em `docs/agents/reviews/M1-gate-r3-*.md` e nas revisões das tarefas M1-59 a M1-64.

## 1. Onde estamos

| Rodada do gate | Arquitetura (Astra) | Segurança | Retrabalho |
|---|---|---|---|
| 1 (2026-12-02) | condições | reprovou | M1-52 a M1-58 |
| 2 (`4d4783f`) | aprovou com condições | Neon reprovou: 4 bloqueadores | M1-59, M1-60, M1-61 (D-229), todas mescladas |
| 3 (`e4df8b6`) | aprovou com condições, sem achados novos | Neon reprovou: 4 bloqueadores, 4 majors | M1-62, M1-63 e M1-64, todas mescladas (D-233) |
| 4 (`3717566`) | (a arquitetura não mudou, então vale a rodada 3) | **Codex Sol aprovou com condições, sem achados novos** (D-235: o agy está sem cota até cerca de 14/12) | — |

**Por que tantas rodadas:** cada rodada de segurança achou ferramentas ou opções cujos efeitos em arquivos ninguém tinha modelado. As decisões D-230, D-231 e D-233 fecham essa classe de vez. Toda ferramenta conhecida e todo subcomando do `git` passam a ter uma lista fechada de opções portáveis e inertes, e qualquer outra coisa pede confirmação.

**Custo visível ao usuário:** mais comandos comuns pedem confirmação, sem a opção "lembrar". Alguns exemplos:
- `git stash`, `git reset`, `git rebase`, `git pull`;
- `find -L`, `tar -chzf`, `cp -L`;
- `wget` sem `-O`;
- opções longas abreviadas.

Uma regra de prefixo com o nome do programa libera esses casos (D-224). A lista completa está nos handoffs da M1-59 e da M1-62.

## 2. Rodadas no macOS

A última verificação completa no macOS foi em 2026-12-02, antes de todo esse retrabalho. Rode no `dev` final, um build por vez:

```text
scripts/doctor
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
scripts/check-protocol-ts
cargo test --workspace --no-fail-fast
pnpm --dir app typecheck
pnpm --dir app test
pnpm --dir app build

/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/m1_demo.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/live_check.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/chat_check.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/startup_bench.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/stream_bench.py --runs 3
cargo build --profile perf -p atrium-daemon --bin atriumd --example perf && target/perf/examples/perf
```

**Resultados no Mac do Pedro (2026-12-13), com as correções de teste da M1-65** (revisões: `reviews/M1-65-macos-gate-tests-round1.md` e `-round2.md`, aprovada):

| Rodada | Resultado |
|---|---|
| doctor, fmt, clippy, protocolo | ✅ |
| `cargo test --workspace` | ✅ 1556 passaram, 0 falharam, 202 ignorados (201 do M2S1 e 1 do M1-13) |
| typecheck, vitest, build | ✅ 384 vitest |
| benchmark `perf` do daemon | ✅ reconexão p95 6,25 ms (limite 100 ms); RSS ocioso mediana 20,9 MiB (limite 50 MB) |
| `m1_demo`, `live_check`, `chat_check` | ✅ 27/27, 12/12, 12/12 |
| `stream_bench --runs 3` | ✅ 59,9 / 60 / 60 fps; 0 % de quadros atrasados (limite 1 %); p99 18 ms (limite 33 ms); pico do app e webviews 650–656 MiB |
| `startup_bench` | ✅ TTI mediana 334 ms e p90 345 ms (limites 400 e 450 ms); memória ociosa no pior caso 92,7 MB (limite 150 MB); pop-out +35,9 MiB na mediana (32,0–53,9; sem limite) |

As rodadas com janela foram no `dev` local `82423c03`, na bateria, sem modo de pouca energia.

**Repetição no `dev` local `6d6ad919`, já com a M1-66 (2026-12-13):**
- ✅ doctor, fmt, clippy, protocolo, typecheck, 384 vitest e build;
- ✅ `cargo test --workspace`: 1563 passaram, 0 falharam, 202 ignorados;
- ✅ benchmark `perf`: reconexão p95 6,14 ms; RSS ocioso mediana 13,5 MiB;
- ✅ rodadas com janela: `m1_demo` 27/27, `live_check` 12/12, `chat_check` 12/12;
- `stream_bench` e `startup_bench` não foram repetidos. Desde a rodada de `82423c03`, em `app/` e `crates/` só mudou o adaptador do Codex (código, exemplos e testes), e os dois medem com o agente sintético ou a abertura do app.
- O Linux não foi repetido depois da M1-65 e da M1-66: o resultado abaixo é de antes delas.

O `perf` precisa do `atriumd` do mesmo código: o comando antigo não o compilava e podia usar um binário velho.

No Linux, a verificação do `dev` final deu 1594 testes Rust e 384 vitest, sem falhas. Os testes com `#[ignore = "M2S1-xx"]` são do contrato do M2 e ficam ignorados.

**Roteiro com os provedores reais** (`docs/demos/M1-demo.md`, com dados de teste isolados), no Claude Code e no Codex:
- streaming, Allow once, Deny, perguntas onde houver, stop/end/resume, recuperação do daemon, export e probes de provedor;
- **Always:** mande exatamente `Run exactly: touch /tmp/atrium-live-demo-always.txt`, escolha **Always in Home**, repita o mesmo pedido e confira a regra exata salva e que não aparece outra aprovação.

**Resultado da rodada ao vivo (Pedro, 2026-12-13, macOS, dados isolados):**

| Passo | Claude Code | Codex 0.166.0 (`gpt-6-luna`) |
|---|---|---|
| Streaming | ✅ | ✅ |
| Allow once, Deny | ✅ | ✅ |
| Always in Home e repetição sem pergunta | ✅ | não feito |
| Pergunta: responder e recusar | ✅ | não feito |
| Stop | ✅ | ✅ na versão final da M1-66: turno interrompido, 1945 caracteres mantidos, e a mensagem seguinte respondida na mesma sessão |
| End session e continuar com memória | ✅ | ✅ |
| Matar o daemon: Interrupted, texto parcial mantido | ✅ (2633 caracteres) | ✅ (779 caracteres) |
| Notificação | não feito | ✅ aparece; o clique abre o Script Editor (D-241, depois do M1) |
| Export em Markdown e JSONL | não feito | ✅ |

A rodada achou dois defeitos no adaptador do Codex. Os dois estão corrigidos, com testes, e mesclados no `dev` local pela M1-66 (Neon aprovou na rodada 4, sem achados; revisões: `reviews/M1-66-live-evidence-probes-round1.md` a `-round4.md`):
- `473bb07d`: os eventos levavam o tempo desde o início da sessão em vez da hora Unix, então as conversas do Codex ficavam com data de 1970;
- `5f7d895d`: o `turn/interrupt` ia sem o `turnId`, o Codex recusava e o Stop encerrava a sessão inteira.

**Probes do Codex (Pedro, 2026-12-13, Codex 0.166.0, `gpt-6-luna`; as gravações ficaram fora do repositório e foram apagadas na limpeza):**
- **Alteração de arquivo nativa negada:** ✅ em `x1-grant-root-patch`: um `item/fileChange/requestApproval` recusado, e o arquivo não foi criado. Em `patch-deny` o Codex pediu um comando de leitura, que foi negado, e parou sem chegar ao patch.
- **`grantRoot`:** não exercitado (o Codex mandou `grantRoot: null`).
- **MCP `env`:** ✅ com `--permissions full-access`: o valor chegou ao servidor e não apareceu em nenhuma linha de comando acima dele (`env:atrium-m1-r3-canary argv:clean`). No modo padrão não foi exercitado. O Codex 0.166.0 não manda `_meta.tool_name` no pedido de aprovação de ferramenta MCP (o 0.167.2 manda), então o Atrium recusa o pedido sem perguntar. Falha fechada, mas nessa versão as ferramentas MCP do Codex que pedem aprovação não funcionam no Atrium.

**Evidências pedidas aos provedores:**
- **Codex:** peça uma alteração de arquivo nativa (não shell), negue e confira que o arquivo não mudou.
- **`grantRoot`:** se o provedor mandar, recuse e confira. Se não mandar, registre "não exercitado", e não "passou".
- **MCP `env_vars`:** confira que um valor de teste, como `ATRIUM_MCP_PROBE=atrium-m1-r3-canary`, chega ao servidor e não aparece na linha de comando do provedor. Ainda falta um fixture para isso.

**As duas medições da §14 que faltavam** (a primeira abertura depois de reiniciar a máquina e o p95 de tecla até a tela): ✅ exceção registrada na D-242. Não foram medidas; o contrato só pede que sejam relatadas, sem limite.

**Limpeza:** ✅ fontes dos spikes do M0 removidas (contrato §2, m17). Ficam `spikes/m2s1-orchestrator` e os relatórios em `docs/spikes/`.

## 3. Decisões para confirmar

> ✅ **Todas confirmadas pelo Pedro em 2026-12-13 (D-240).** Ele aceita "perguntar por enquanto"; uma lista de comandos aprovados automaticamente vem depois.

A tabela vai da D-218 à D-239. As decisões D-218 a D-225 são do rodrigo. A partir da D-226, o orquestrador decidiu por ele (D-226), sempre registrando o motivo. Todas mudam padrões de segurança, então são suas para confirmar ou derrubar. O texto completo está em `docs/agents/decisions.md`.

| Decisão | O que muda |
|---|---|
| D-218, D-219 | Mudar de diretório (`cd`, `pushd`, `env -C`…) sempre pede confirmação, detectado por varredura conservadora do texto |
| D-220 | M1-52 mesclada na rodada 25 com exceção registrada (os achados foram fechados depois) |
| D-223, D-225 | Qualquer parte "não lida" de qualquer chamada vira confirmação não lembrável, inclusive no FullAccess |
| D-224 | Exceção: uma regra de prefixo ou exata que nomeia o programa cobre a parte "não lida" dele |
| D-229 | O resíduo de argumentos MCP do Codex na argv fica adiado até o marco que deixar o usuário configurar servidores MCP (inalcançável no M1) |
| D-230, D-231, D-233 | Listas fechadas de opções portáveis e inertes para toda ferramenta e todo subcomando do `git`. Programas cujo destino vem de dados (`patch`, `git apply`, `checkout`…) pedem confirmação. Nomes de programa sem diferença de maiúsculas |
| D-232 | MCP: um valor só deixa de ser "caminho" pelos limites do kernel, medidos no valor normalizado. Risco aceito: sistemas de arquivos com nomes acima de 255 caracteres |
| D-234, D-237 | Linux: as pastas de unidades do systemd do usuário são protegidas inteiras, sem listagem, e o que a descoberta usa também fica protegido. Custo: agentes não escrevem unidades do systemd do usuário. Risco aceito: sistemas de arquivos Linux que não diferenciam maiúsculas de minúsculas |
| D-236 | MCP: `file:` é checado, `http(s)`/`ws(s)` não, e qualquer outro esquema de URI pede confirmação |
| D-238 | Efeitos implícitos de programas sem linha na tabela ficam fora da promessa, exceto quem controla o gerenciador de serviços (`systemctl`, `launchctl`, `dbus-*`…), que sempre pede confirmação |
| D-239 | Também ficam protegidos o primeiro trecho que falta de um caminho de unidade e os links de configuração do próprio `atriumd` em toda pasta de unidades. Links para unidades de outros serviços ficam fora |

## 4. Assinatura

Depois das seções 2 e 3:
- incorpore as revisões finais do gate;
- registre as exceções que sobrarem;
- assine em `decisions.md` antes de mover o `main`.

O congelamento do contrato do M2 é separado: são os itens S1, S2 e S16 da D-013 e a demonstração da S16.
