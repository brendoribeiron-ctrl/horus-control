# Horus-control

Feito por **Brendo/Pocoyo**.

KVM por software para Windows, escrito em Rust: um teclado e um mouse controlando
dois PCs pela rede, indo e voltando pelas bordas dos monitores (no estilo do Input Director).
Também tem um modo de **segundo mouse**: um mouse de outro PC (ou um segundo mouse
local) vira um cursor independente no mesmo monitor, via toque sintético.

> Estado: protótipo. Funciona na rede local; testado em loopback e com a interface.
> Veja as limitações no fim.

## Recursos

- Arrumação dos monitores dos dois PCs num canvas, como a tela de Vídeo do Windows: o cursor passa
  exatamente onde as bordas se encostam, com qualquer número de monitores e resoluções diferentes
- Teclado e mouse (botões, rolagem vertical e horizontal)
- Área de transferência sincronizada (texto, imagens e arquivos)
- Conexão criptografada (ChaCha20-Poly1305), chave da sessão nova a cada conexão
- Senha opcional (sem senha, só aceita PCs da rede local)
- **2 cursores na mesma tela**: modo "2 mouses neste PC", ou um mouse vindo de outro PC
  (clique esquerdo por toque sintético; clique direito, meio e rolagem por salto do cursor)
- Interface com ícone na bandeja, ou linha de comando
- Executáveis únicos, sem dependências em tempo de execução

## Uso pela interface

Abra o `horus-control.exe` sem argumentos (duplo clique). É um único executável: sem
argumentos mostra a janela; com argumentos roda como motor de linha de comando.
Escolha o modo, a porta e uma senha (a mesma nos dois PCs). Um PC deixa o campo IP vazio
(aguarda), o outro informa o IP do primeiro. A interface é feita em Tauri (HTML/CSS/JS em `ui/`).

### Achar o outro PC

Com o Horus aberto nos dois PCs, cada um aparece em **Conectar > PCs na rede** do outro, com o nome do PC,
o IP e se esta esperando conexao. O botao **Conectar** preenche o IP e a porta e ja inicia; nao
precisa digitar IP nem rodar ipconfig. O IP deste PC tambem fica na tela Conectar (clique copia).

Por baixo, cada Horus manda a cada 2 s um aviso UDP pequeno na rede local (porta 47777) com o nome
do PC, a porta e o estado; nao vai senha nem nada secreto, e a conexao continua pedindo a senha e
criptografada. Se o PC chegar por mais de uma placa (rede local e VPN como Radmin), vale o IP da
mesma rede deste PC. Se o outro PC nao aparecer, confira se o Firewall do Windows liberou o Horus
na rede privada.

### Monitores

Na seção **Monitores**, os monitores deste PC aparecem em bege e os do outro PC em azul. Ao
conectar, o outro PC manda a lista real de monitores dele; antes disso dá para adicionar ou tirar
monitores à mão. Arraste o bloco azul para onde o outro PC fica na sua mesa: ele encaixa encostado
nos seus monitores, e a linha clara mostra por onde o cursor passa. A arrumação vale na hora (mesmo
com o programa rodando) e é enviada ao outro PC, espelhada. Saindo pela ponta do conjunto, o cursor
dá a volta e entra pela outra ponta.

## Uso pela linha de comando

```
horus-control link <porta> <senha> <left|right|top|bottom> [ip-do-outro-pc]
horus-control receive <porta> <senha>
horus-control send <ip> <porta> <senha>
```

Exemplo, PC A à esquerda do PC B:

```
# PC A (escuta)
horus-control link 7777 minhasenha right
# PC B (conecta)
horus-control link 7777 minhasenha left IP-DO-A
```

Use `-` no lugar da senha para lê-la da variável de ambiente `HORUS_PASSWORD`.

**Atalhos** (todos personalizáveis na seção *Atalhos* da janela): padrão `Ctrl+Alt+Pause` devolve o
cursor ao PC de origem (nos dois PCs), `Ctrl+Alt+Insert` alterna de PC sem usar a borda, `Ctrl+Alt+Q`
fecha o programa. `Ctrl+Alt+End` é a saída de emergência fixa.

**Travar a borda:** `Ctrl+Alt+Home` prende o cursor no PC em que ele está (vale nos dois PCs, até apertar de
novo); a linha entre os monitores fica tracejada. Os atalhos de voltar e de alternar continuam funcionando.
Com a opção *Travar em tela cheia*, a borda trava sozinha enquanto a janela em uso ocupar o monitor inteiro.

**Conectar sozinho:** depois de conectar uma vez, os dois PCs voltam a se conectar só de abrir o Horus nos
dois. O outro PC é achado pelo nome, mesmo que o IP mude. *Parar* vale até abrir o programa de novo; para não
conectar mais ao abrir, desligue em Opções. Os dois PCs precisam da versão 0.10 ou mais nova.

**Ligar o outro PC pela rede (Wake-on-LAN):** depois de conectar uma vez com a versão 0.10, quando o outro PC
sai da rede aparece o botão *Ligar* no cartão **Status**. O Horus só faz o pedido; quem liga é a placa de rede
do outro PC, e nele é preciso:

1. Na BIOS/UEFI, ativar *Wake on LAN* (também aparece como *Power On By PCI-E* ou *Resume by LAN*) e desativar *ErP*.
2. No Windows, em Gerenciador de Dispositivos > placa de rede: na aba *Gerenciamento de Energia*, permitir que
   o dispositivo acorde o computador; na aba *Avançado*, ativar *Wake on Magic Packet*.
3. Se funcionar suspenso mas não desligado, desativar a *Inicialização rápida* do Windows.
4. Usar cabo de rede (no Wi-Fi raramente funciona) e estar na mesma rede local.
5. Para conectar sem mexer nele, deixar *Iniciar com o Windows* ligado. O Horus abre depois do login.

**Conexão estável:** batimento a cada 1 s (queda detectada em ~6 s, com o motivo no registro e
reconexão automática), envio em fila separada (rede lenta nunca trava mouse/teclado) e vigia que
libera o mouse/teclado se o programa travar.

## PC com mais de uma rede

Se o PC tem IP em varias faixas (192.168.0.x, 192.168.80.x, VPN, maquina virtual), clique em
**Conectar > Selecionar IP**. A janela mostra todos os IPs deste PC, com o nome da placa e a faixa;
escolha o da rede que liga os dois PCs. A busca, o IP mostrado na tela e a conexao passam a usar so
essa faixa, e conexoes vindas de outras sao recusadas. Da para digitar uma faixa: `192.168.80.x`,
`10.0.x.x` ou `192.168.80.0/22`. Escolha a mesma faixa nos dois PCs. Em VPN (Radmin, Tailscale) use
senha; no Tailscale a busca automatica nao funciona, entao digite o IP do outro PC.

## Seção Cursores (Windows)

Muda a aparencia do cursor do outro PC (quando ele aparece aqui) e do cursor deste PC:

- **Cor:** pinta a seta do seu esquema do Windows, na cor que voce escolher.
- **Pacote:** troca todas as formas (seta, link, texto, ocupado...), como os esquemas do Windows. Lista os
  que ja estao instalados e aceita pacotes baixados: em **Pacote > Adicionar**, escolha o arquivo `.inf` ou
  qualquer cursor da pasta (extraia o .zip antes). Nada e instalado no Windows.
- **Imagem:** usa uma foto ou desenho seu (PNG, JPG, GIF, WEBP, BMP, ICO) ou um cursor pronto (CUR, ANI).
  Clique no desenho para escolher a ponta do clique. GIF, WEBP e ANI animados continuam animados.
- **Tamanho:** de 50% a 400%.

O cursor deste PC so muda enquanto o Horus esta aberto; ao sair, volta o do Windows. A escolha vale em
cada PC separadamente.

## Linux (Zorin OS, Ubuntu e derivados)

O PC com Linux **recebe** o mouse e o teclado do PC com Windows (modo Vai e volta), e a area de
transferencia (texto e imagens) passa nos dois sentidos. Funciona no X11 e no Wayland.

1. Baixe o `horus-control-linux` do release mais recente e de permissao de execucao:
   `chmod +x horus-control-linux`, depois abra com `./horus-control-linux`.
2. Na primeira vez, abra **Ajustes** e, em Permissao, clique em **Liberar** e digite a senha do
   Linux: isso instala uma regra do udev (`/etc/udev/rules.d/60-horus-control.rules`) que libera o
   `/dev/uinput` para quem esta usando o PC, o mesmo que a Steam faz para controles. Se continuar
   faltando, saia da sessao e entre de novo.
3. No Windows, use o modo Vai e volta e clique em **Conectar** no PC Linux que aparece no Status (ou
   digite o IP que aparece em Conectar, na janela do Linux).

Como funciona: o mouse e o teclado entram pelo kernel (`/dev/uinput`), por isso funcionam no
Wayland, onde programas comuns nao podem mover o cursor. O mouse do Horus e de posicao absoluta: o
programa sabe sempre onde o cursor esta e devolve o controle ao Windows quando ele passa da borda. A
area de transferencia passa pelo X11 (no Wayland, pelo XWayland que o GNOME ja traz).

Precisa das bibliotecas `libwebkit2gtk-4.1-0` e `libayatana-appindicator3-1` (o Zorin ja vem com
elas; se faltar: `sudo apt install libwebkit2gtk-4.1-0 libayatana-appindicator3-1`).

Ainda nao: mandar o mouse do Linux para o Windows, copiar arquivos entre os dois e os modos 02 a 05.
Enquanto o Windows controla o Linux, o mouse fisico do Linux faz o cursor pular de volta ao ponto
onde o Windows o deixou.

## Compilar

Precisa do Rust e do Visual Studio Build Tools (workload C++).

```
cargo build --release
```

Gera um único arquivo: `target/release/horus-control.exe`.

## Limitações

- Não envia `Ctrl+Alt+Del`; não funciona na tela de login nem em apps como administrador
  no PC controlado (exigiria um serviço do Windows)
- A chave é derivada da senha: use uma senha longa
- A senha fica no `%APPDATA%\horus-control\config.ini`, criptografada pelo Windows (DPAPI): só abre na sua
  conta, neste PC. Um programa rodando na sua conta ainda consegue pedir ao Windows para abri-la. No Linux
  ela fica em texto, num arquivo que só o dono pode ler
- O Linux só recebe (veja a seção acima)

## Aviso

Este programa permite que outro computador digite e clique neste. Use só em redes de
confiança e com senha forte.

## Dois cursores no vai e volta

Com a opcao `Dois cursores` ligada (padrao), o mouse que atravessa a borda aparece no outro PC como um
cursor vermelho, e o mouse daquele PC continua livre. O Windows so tem um cursor de verdade para os
programas, entao enquanto um botao do vermelho estiver apertado (esquerdo, direito ou do meio) o
cursor real fica com ele: clicar, segurar, arrastar e o menu do botao direito funcionam no ponto do
vermelho. Nesse tempo o cursor do PC aparece como um desenho branco que continua andando com o
mouse dele, e volta a ser o cursor real quando o vermelho solta. Nenhum clique se perde: se um
clicar enquanto o outro esta com o botao apertado, o clique fica guardado e acontece logo que o
outro solta, no ponto onde foi feito. Clicar exatamente ao mesmo tempo nao da: o Windows so tem um
cursor para os programas (ate caneta e toque simulados movem esse mesmo cursor).

**Clique simultaneo (experimental, ligado por padrao):** em botoes, caixas de texto, listas e
janelas classicas do Windows, o clique esquerdo do vermelho vai direto para a janela, sem usar o
cursor: os dois clicam ao mesmo tempo e o cursor do PC nem se mexe. O Windows nao avisa se um
clique mandado assim funcionou, entao so vai direto o tipo de janela em que se sabe que funciona;
navegador, jogos e apps modernos, arrastar e o botao direito usam o clique normal. O registro
mostra quais tipos de janela usaram cada jeito. Desliga em Ajustes.

Os dois desenhos copiam a seta do Windows de quem usa (esquema e tamanho escolhidos em Mouse >
Ponteiros): o do cursor do PC fica igual a ela, e o vermelho tem o mesmo formato, com o miolo vermelho.

## Iniciar com o Windows

A opcao `Iniciar junto com o Windows` copia o programa para `%LOCALAPPDATA%\Programs\Horus-control` e o
registra na inicializacao do usuario (chave Run), como os apps comuns. Iniciado assim, ele abre sem
pedir administrador; para controlar janelas de administrador (Gerenciador de Tarefas), abra-o pelo
atalho normal. Desmarcar a opcao remove a entrada e a copia.

## Atualizar

Na janela, `Procurar atualizacao` consulta o release mais recente no GitHub; `Atualizar agora`
baixa o exe, confere o SHA256 publicado nas notas do release e reabre o programa ja na versao nova.
Pela linha de comando: `horus-control update`.

Fechar a janela (X) deixa o programa rodando na bandeja. Para encerrar de vez: botao `Sair` em Ajustes, na
janela, ou clique direito no icone da bandeja > `Sair (encerrar)`.

## Antivirus

O Windows Defender pode bloquear o exe como `Trojan:Win32/Bearfoos.B!ml`. E um falso positivo de
deteccao automatica; veja [SIGNING.md](SIGNING.md) para conferir o arquivo e o plano de assinatura.

## Licenca

MIT, (c) 2026 Brendo/Pocoyo. Veja [LICENSE](LICENSE).
