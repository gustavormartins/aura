# AURA no Linux x86-64

A branch `linux-port` produz um ELF PIE chamado `larp`. O aplicativo faz inspeção estática de PE32+ e executa uma carga sintética própria em Vulkan. Ainda não inicia jogos. O backend D3D12 permanece separado por alvo no Cargo e no Rust.

## Compilação no Fedora 44

O ambiente verificado tinha Rust 1.98.1, GCC, binutils, pkg-config, vulkan-headers, vulkan-loader-devel, glslang, spirv-tools e sdl2-compat-devel. A suíte de software usa mesa-vulkan-drivers. A suíte física usa o driver NVIDIA com Vulkan e nvidia-smi. Mantenha os arquivos de entrada e os caches privados fora do repositório.

```sh
cd ~/Games/AURA
git branch --show-current
cargo +1.98.1 build --locked --release -p larp
readelf -h target/release/larp
cargo +1.98.1 test --workspace --locked
bash tests/native-vulkan/run-1660-super.sh lavapipe
bash tests/native-vulkan/run-1660-super.sh gtx
```

Com as dependências em cache, use `--offline` no Cargo. O script compila o ELF de desenvolvimento, confere o tipo DYN e verifica o objeto C com `readelf -rW`. O Cargo usa `pic(true)` e o teste independente usa `-fPIC`. O programa Wayland separado usa `-fPIE -pie`. A resolução de dependências existente permite manter o Cargo.lock.

O modo `gtx` exige GPU discreta NVIDIA com nome GTX 1660 SUPER. Confira o nome e o PCI ID nos logs. Execute dentro da sessão Wayland para incluir a apresentação. Sem WAYLAND_DISPLAY essa etapa é pulada. O modo `lavapipe` fixa o ICD de software para testes funcionais.

## Como usar

```sh
app=./target/release/larp
cache="$(mktemp -d)"
SMOKE_REQUIRE_1660_SUPER=1 "$app" probe "$cache"
SMOKE_REQUIRE_1660_SUPER=1 "$app" probe "$cache"
# Substitua o caminho por uma imagem PE32+ própria e acessível.
arquivo=/caminho/para/programa.exe
"$app" inspect --imports --exports "$arquivo"
"$app" preflight "$arquivo"
```

O primeiro probe usa uma pasta vazia. O segundo oferece o cache salvo ao driver. Não importe caches de terceiros. O cabeçalho v2 confere fabricante, dispositivo, versão do driver e da API, UUID do cache Vulkan e uma impressão BLAKE3 do tradutor, entrada, SPIR-V e estado da carga. Não há garantia de acerto por pipeline ou de que o cache interno do driver esteja frio.

`preflight` mostra tipo, DLL, símbolo e estado em colunas separadas por tabulação. Termina com erro se houver imports ausentes ou uma imagem inválida. Cada imagem é independente. O mapeamento de dados valida limites e sobreposições, inicializa com zeros e aceita relocações ABSOLUTE e DIR64. O teste sintético muda a base, resolve imports comuns e tardios antecipadamente e verifica o conteúdo TLS. O limite é 512 MiB de imagem mapeada e 16 MiB por modelo TLS. Não há salto ao entry point, execução de callbacks, TEB, despacho de exceções ou carregamento recursivo de DLLs.

## Superfície nativa

- A HLE liga funções Win64 a implementações Rust e rotinas System V com assinaturas explícitas. Inclui IDs de processo e thread, último erro por thread, relógios, locks SRW compartilhados e exclusivos, memória do CRT e alocação XMem padrão de CPU. As variantes XMem com hooks, endereços de 32 bits e tipos de memória especiais ficam fora do suporte. Símbolos desconhecidos permanecem com slot nulo.
- O probe chama duas funções Win64 conhecidas da imagem sintética e traduz um programa compute GFX10 mínimo contido no modelo TLS. A suíte também testa os subconjuntos escalar, vetorial e de memória do tradutor existente. Vertex e fragment vêm de GLSL próprio compilado no build. A cobertura ainda não inclui tradução geral de comandos Xbox ou shaders gráficos GFX10.
- O registro PreparedPipelines prepara os dois pipelines durante a carga. Uma chave inesperada devolve a máquina de estados ao carregamento e impede novos quadros. O probe termina com erro se essa situação ocorrer. Os testes do registro cobrem a retomada após preparação. O contador cobre chamadas explícitas a vkCreate*Pipelines, sem visibilidade sobre compilação interna do driver.
- O perfil limita alocações explícitas a 6 GiB e, com VK_EXT_memory_budget, preserva 10% do orçamento de cada heap local. Sem a extensão vale o limite fixo. O teste prepara textura, mipmaps e descriptors antes do loop e reutiliza os recursos. A apresentação FIFO usa um semáforo por imagem. Ainda faltam streaming contínuo, política de expulsão, redimensionamento e integração da swapchain com o renderizador da aplicação.
- Não se exige ray tracing nem aceleração por Tensor Cores. Um filtro espacial de passagem única é uma opção para avaliação futura. Faltam frames representativos para medir qualidade, custo e resolução apropriada.

## Diagnóstico de inicialização e dependências

```sh
./target/release/larp dependencies "/caminho/para/pasta-de-dlls"
SMOKE_REQUIRE_1660_SUPER=1 ./target/release/larp self-test
python3 tests/native-vulkan/paired.py "$HOME/medicoes-aura-$(date +%s)"
```

O comando `dependencies` examina arquivos regulares .dll no primeiro nível, sem seguir links. Cada linha TSV traz solicitante, biblioteca, símbolo e estado. `HLE` indica um endereço nativo resolvido, `export` identifica um RVA de outra imagem e `missing` indica uma referência pendente. A consulta aceita nomes, ordinais e encaminhamentos com limite de profundidade. A tabela de exceções é validada por intervalos. A recuperação de RIP e RSP requer um corpo de função fora do epílogo, uma pilha capturada e um subconjunto de prólogos AMD64. Não há despacho SEH.

`self-test` usa o interpretador restrito e o shader escalar sintético com leitura de volta. `interpret` continua limitado a instruções e serviços sem argumentos explicitamente autorizados. O registro de HLE do preflight é mais amplo. Os testes de callbacks de CRT e FLS usam apenas funções sintéticas Win64. TLS dinâmico usa o thread do host, com uma fibra implícita por thread. Não há troca de fibras ou PEB/TEB completo. Há operações de heap e reservas privadas sem execução, com commit e decommit de páginas alinhadas. A HLE de arquivos aceita leituras síncronas de arquivos regulares previamente montados por `mount_read_only`. O namespace começa vazio. CloseHandle cobre esses handles de arquivo.

O comparador usa 20 pares alternados em uma GPU NVIDIA estrita com VK_EXT_memory_budget e grava uma tabela TSV e os logs dos 4.800 quadros, além do aquecimento inicial. O diretório de saída deve ser novo. O perfilamento usa `SMOKE_TRACE_FRAMES` para emitir os tempos de cada etapa depois do loop. Não limpe o cache global do driver.

## Como interpretar os tempos

Os campos `driver_*_create_ns` medem chamadas síncronas de criação. Os campos `*_prepare_us` incluem o preparo do estágio. `synthetic_offscreen` mede 120 iterações com compute, desenho, esperas e conferência dos pixels pelo host. O programa Wayland mede 120 ciclos separados com limpeza da imagem, apresentação FIFO, espera da fila e eventos SDL. Os percentis usam a ordem das amostras classificadas. Estas cargas não permitem estimar FPS de jogo, ausência de travamentos ou desempenho de uma cena completa.
