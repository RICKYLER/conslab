import type { LangCode } from "../types";

const PT_BR: Record<string, string> = {
  "Tour": "Tour",
  "Features": "Recursos",
  "Workflow": "Fluxo",
  "Download": "Baixar",
  "News": "Novidades",
  "Source code": "Código-fonte",
  "Donate": "Apoiar",
  "Edit freely. Meet ConsLab.": "Edite livremente. Conheça o ConsLab.",
  "A free and open-source video editor for Windows, macOS and Linux, written from scratch in Rust. Cut, mix, color and finish in one fast timeline.": "Um editor de vídeo gratuito e de código aberto para Windows, macOS e Linux, escrito do zero em Rust. Corte, misture, corrija cores e finalize em uma linha do tempo rápida.",
  "Download for free": "Baixar gratuitamente",
  "Support the project": "Apoiar o projeto",
  "See it in action": "Veja em ação",
  "Effects": "Efeitos",
  "Transitions": "Transições",
  "Generators": "Geradores",
  "Color": "Cor",
  "Audio": "Áudio",
  "From raw clips to final render": "Dos clipes brutos à renderização final",
  "Everything is one drag or one key away. Explore each stage of the ConsLab pipeline.": "Tudo está a um arraste ou uma tecla de distância. Explore cada etapa do fluxo do ConsLab.",
  "Keep ConsLab free": "Mantenha o ConsLab gratuito",
  "No ads, no subscriptions, no paywalled features. ConsLab is funded by people like you: every contribution keeps the project going.": "Sem anúncios, sem assinaturas, sem recursos pagos. O ConsLab é mantido por pessoas como você: cada contribuição mantém o projeto vivo.",
  "Support on Ko-fi": "Apoiar no Ko-fi",
  "From any country, in a few clicks.": "De qualquer país, em poucos cliques.",
  "Donate with PIX": "Doar com PIX",
  "For donors in Brazil, in seconds.": "Para doadores no Brasil, em segundos.",
  "Made by people who edit": "Feito por quem edita",
  "What's new": "Novidades",
  "Read what changed": "Leia o que mudou",
  "Back to top": "Voltar ao topo",
  "Thanks for downloading ConsLab!": "Obrigado por baixar o ConsLab!",
  "It's free and always will be. If it helps you, a small donation keeps it going.": "Ele é gratuito e sempre será. Se ele ajudar você, uma pequena doação ajuda a mantê-lo vivo.",
};


export function tr(lang: LangCode, text: string): string {
  if (lang === "en") return text;
  return PT_BR[text] ?? text;
}
