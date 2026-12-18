# Assinatura do executavel

O Windows Defender bloqueia o `horus-control.exe` como `Trojan:Win32/Bearfoos.B!ml`. O `!ml` indica
deteccao por aprendizado de maquina: o programa captura teclado e mouse, abre uma porta de rede, pede
administrador e transfere arquivos, como um acesso remoto faria, e o exe nao tem assinatura digital.
E um falso positivo; o codigo esta todo neste repositorio.

## Enquanto nao ha assinatura

1. Confira o SHA256 do exe com o das notas do release (`Get-FileHash horus-control.exe`).
2. Envie o falso positivo: https://www.microsoft.com/en-us/wdsi/filesubmission
   (Software developer > Incorrectly detected as malware).

## Assinatura gratuita (SignPath Foundation)

Projetos de codigo aberto podem ter o exe assinado gratuitamente pela SignPath Foundation:
https://signpath.org/apply

Requisitos ja atendidos neste repositorio:
- licenca de codigo aberto (MIT, arquivo `LICENSE`);
- build publica e automatica no GitHub Actions (`.github/workflows/release.yml`);
- o exe tem nome, versao, descricao e icone.

Depois da aprovacao:
1. Crie o segredo `SIGNPATH_API_TOKEN` no repositorio (Settings > Secrets and variables > Actions).
2. Descomente o passo "Assinar (SignPath)" em `release.yml` e preencha o id da organizacao.
3. Envie uma tag nova (`git tag v0.5.2 && git push --tags`); o release recebe o exe assinado.
