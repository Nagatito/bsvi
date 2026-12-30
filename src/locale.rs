use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

static PORTUGUESE: AtomicBool = AtomicBool::new(false);
static LANGUAGE: AtomicU8 = AtomicU8::new(0);

pub fn load() {
    let choice = crate::config::read(|cfg| cfg.language.clone());
    let value = match choice.trim() {
        "pt-BR" => 1,
        "en" => 2,
        _ => 0,
    };
    LANGUAGE.store(value, Ordering::Release);
}

pub fn choice() -> usize {
    usize::from(LANGUAGE.load(Ordering::Acquire))
}

pub const CHOICES: usize = 3;

pub fn name(choice: usize) -> &'static str {
    match choice {
        1 => "Português (Brasil)",
        2 => "English",
        _ => text("Automatic"),
    }
}

pub fn select(choice: usize) -> std::io::Result<()> {
    let value = ["auto", "pt-BR", "en"]
        .get(choice)
        .ok_or_else(|| std::io::Error::other("invalid language"))?;
    crate::config::update(|cfg| {
        cfg.language = (*value).to_owned();
    })?;
    LANGUAGE.store(choice as u8, Ordering::Release);
    Ok(())
}

pub fn portuguese() -> bool {
    match LANGUAGE.load(Ordering::Acquire) {
        1 => true,
        2 => false,
        _ => PORTUGUESE.load(Ordering::Acquire),
    }
}

pub fn update(hash: u32) -> bool {
    // GET_CURRENT_LANGUAGE returns JOAAT keys, including the fallback "en".
    let portuguese = matches!(hash, 0xBCC4_F740 | 0x6FCD_F60B | 0xCEFF_B43A);
    let changed = PORTUGUESE.swap(portuguese, Ordering::AcqRel) != portuguese;
    changed && LANGUAGE.load(Ordering::Acquire) == 0
}

pub fn text(english: &str) -> &str {
    if !portuguese() {
        return english;
    }
    match english {
        "available" => "disponível",
        "View update" => "Ver atualização",
        "Installed:" => "Instalada:",
        "What's new" => "Novidades",
        "Update" => "Atualizar",
        "Continue" => "Continuar",
        "Experimental update" => "Atualização experimental",
        "The update installs after you close" => "A atualização será instalada",
        "the game. You can also use GitHub." => "ao fechar o jogo. Ou use o GitHub.",
        "Downloading update…" => "Baixando atualização…",
        "You can keep playing." => "Você pode continuar jogando.",
        "Update ready" => "Atualização pronta",
        "Close the game to install." => "Feche o jogo para instalar.",
        "Download complete" => "Download concluído",
        "Close and reopen the game" => "Feche o jogo e abra novamente",
        "to finish updating." => "para concluir a atualização.",
        "Restart the game to install" => "Reinicie o jogo para instalar",
        "Back to game" => "Voltar ao jogo",
        "Simulation complete" => "Simulação concluída",
        "No files were changed." => "Nenhum arquivo foi alterado.",
        "Loading release notes…" => "Carregando novidades…",
        "Could not load release notes." => "Não foi possível carregar as novidades.",
        "No release notes." => "Esta versão não tem notas.",
        "Update failed. Try again or use GitHub." => {
            "Falha ao atualizar. Tente novamente ou use o GitHub."
        }
        "Disabled" => "Desativado",
        "All wallpapers" => "Todos",
        "Favorites only" => "Apenas favoritos",
        "Standard" => "Padrão",
        "High" => "Alta",
        "All" => "Todos",
        "Favorites" => "Favoritos",
        "Gallery options" => "Opções da galeria",
        "LB / RB or Q / Tab: tabs" => "LB / RB ou Q / Tab: abas",
        "Preview only: ringtone service unavailable." => "Só prévia. Toques indisponíveis.",
        "Set game folder in Settings (audio.rpf)." => "Defina a pasta do jogo em Configurações.",
        "Game folder" => "Pasta do jogo",
        "Select folder (audio.rpf)" => "Selecionar pasta (audio.rpf)",
        "Selecting folder..." => "Selecionando pasta...",
        "audio.rpf ready" => "audio.rpf pronto",
        "audio.rpf not found" => "audio.rpf não encontrado",
        "Audio hook unavailable" => "Áudio indisponível",
        "Checking audio.rpf..." => "Verificando audio.rpf...",
        "Open folder" => "Abrir pasta",
        "Reload files" => "Recarregar arquivos",
        "Preview volume" => "Volume da prévia",
        "Ringtones" => "Toques",
        "Wallpapers" => "Papéis de parede",
        "Settings" => "Configurações",
        "Original wallpaper" => "Papel de parede original",
        "Custom wallpapers disabled" => "Papéis personalizados desativados",
        "Updated to" => "Atualizado para",
        "More options" => "Mais opções",
        "X / B: Options" => "X / B: Opções",
        "Confirm: Apply" => "Confirmar: Aplicar",
        "Add to favorites" => "Favoritar",
        "Remove from favorites" => "Remover dos favoritos",
        "Delete" => "Excluir",
        "Back" => "Voltar",
        "Delete wallpaper?" => "Excluir papel de parede?",
        "Delete ringtone?" => "Excluir toque?",
        "Ringtone deleted." => "Toque excluído.",
        "Could not delete ringtone." => "Não foi possível excluir o toque.",
        "The file will be permanently removed." => "O arquivo será removido.",
        "Unavailable" => "Indisponível",
        "Could not apply wallpaper." => "Não foi possível aplicar.",
        "Could not save favorite." => "Não foi possível salvar o favorito.",
        "Could not delete wallpaper." => "Não foi possível excluir o papel.",
        "View update on GitHub" => "Ver atualização no GitHub",
        "You're on the latest version" => "Você está na versão mais recente",
        "Checking for updates…" => "Verificando atualizações…",
        "Couldn't check for updates" => "Não foi possível verificar atualizações",
        "Adjust clip" => "Ajustar trecho",
        "Start" => "Início",
        "End" => "Fim",
        "Listen to clip" => "Ouvir trecho",
        "Apply clip" => "Aplicar trecho",
        "Loading waveform..." => "Carregando forma de onda...",
        "Left/right adjusts position." => "Esq./dir. ajusta a posição.",
        "Confirm · Ringtone options" => "Confirmar · Opções do toque",
        "Automatic" => "Automático",
        "Confirm · Apply and listen" => "Confirmar · Aplicar e ouvir",
        "Confirm · Restore original" => "Confirmar · Restaurar original",
        "Playing preview…" => "Reproduzindo prévia…",
        "Left/right adjusts blur." => "Esq./dir. ajusta o desfoque.",
        "Checking wallpaper folder..." => "Procurando imagens...",
        "Wallpaper added." => "Imagem importada.",
        "Add from URL" => "Adicionar URL",
        "Apply" => "Aplicar",
        "Adjust crop" => "Ajustar corte",
        "Stick / arrows: Move" => "Analógico / setas: Mover",
        "D-pad L/R or Tab: Buttons" => "Direcional E/D ou Tab",
        "Reset" => "Redefinir",
        "Save crop" => "Salvar corte",
        "Loading original image..." => "Carregando imagem original...",
        "Could not save crop." => "Falha ao salvar o corte.",
        "Could not open original." => "Falha ao abrir a imagem.",
        "Import from URL" => "Importar por URL",
        "Paste a direct HTTPS link" => "Cole um link HTTPS direto",
        "Live" => "Animados",
        "Live only" => "Apenas animados",
        "to a PNG, JPEG, GIF or WebP." => "para um PNG, JPEG, GIF ou WebP.",
        "Downloading image..." => "Baixando imagem...",
        "Up to 32 MB" => "Até 32 MB",
        "Cancel" => "Cancelar",
        "Import" => "Importar",
        "Clipboard is unavailable." => "Área de transferência indisponível.",
        "Clipboard has no usable link." => "Nenhum link válido para colar.",
        "Saved to folder. Reopen gallery." => "Imagem salva. Reabra a galeria.",
        "Download interrupted." => "Download interrompido.",
        "Download failed. Check the link." => "Falha no download. Confira o link.",
        "Use a direct HTTPS image link." => "Use um link HTTPS direto para a imagem.",
        "A download is still stopping." => "Aguarde o cancelamento do download.",
        "Could not start download." => "Falha ao iniciar o download.",
        "Image exceeds 32 MB." => "A imagem excede 32 MB.",
        "Image exceeds 40 megapixels." => "A imagem excede 40 megapixels.",
        "Link must point to a PNG, JPEG, GIF or WebP." => "O link deve apontar para um PNG, JPEG, GIF ou WebP.",
        "WebP exceeds the animation limits." => "WebP excede os limites de animação.",
        "GIF exceeds the animation limits." => "GIF excede os limites de animação.",
        "This image could not be read." => "Não foi possível ler a imagem.",
        "Import cancelled." => "Importação cancelada.",
        "Could not write wallpaper file." | "Could not save wallpaper file." => {
            "Falha ao salvar a imagem."
        }
        "Gallery full. Remove an imported image." => "Galeria cheia. Remova uma imagem.",
        "Restart BSVI to import more images." => "Reinicie o jogo para importar mais.",
        "Wallpaper folder unavailable." => "Pasta de imagens indisponível.",
        "Original ringtone" => "Original do jogo",
        "In use" => "Em uso",
        "No custom ringtones" => "Nenhum toque personalizado",
        "Add MP3 or WAV files to" => "Adicione arquivos MP3 ou WAV em",
        "Back · BSVI menu" => "Voltar · Menu do BSVI",
        "The list refreshes when reopened." => "A lista atualiza ao reabrir Toques.",
        "Confirm · Use ringtone" => "Confirmar · Usar toque",
        "Custom audio plays in the Dreamy slot." => "Toque personalizado no slot Onírico.",
        "Ringtone folder unavailable." => "Pasta de toques indisponível.",
        "Character unavailable." => "Personagem indisponível.",
        "Preparing ringtone..." => "Preparando toque...",
        "Ringtone saved." => "Toque salvo.",
        "Ringtone service unavailable." => "Recurso de toques indisponível.",
        "Could not open audio file." => "Não foi possível abrir o áudio.",
        "Could not save ringtone." => "Não foi possível salvar o toque.",
        _ => english,
    }
}
