# Utiliser vos bibliothèques avec un assistant d'IA

Un assistant comme Claude peut chercher dans vos documents, en lire des passages et répondre en citant la
page : « Lesquels de mes livres parlent des marées ? », « Résume le troisième chapitre ». Si vous le
permettez, il peut aussi ajouter des documents ou corriger des fiches.

## Avant de commencer

- Ce que l'assistant lit est envoyé à l'entreprise qui le fournit. Il s'agit des titres, des fiches et du
  texte des pages. Seul un modèle qui fonctionne sur votre ordinateur les garde chez vous.
- Un assistant en ligne ne peut joindre que les serveurs accessibles depuis Internet.
- Certains assistants, comme ChatGPT, ne permettent pas de donner un jeton : ils ne peuvent pas encore se
  connecter.

## Connecter l'assistant

1. Ouvrez les **Préférences**. Sous **Jetons d’API**, donnez au jeton le nom de l'assistant.
2. Choisissez l'**Usage** **Assistant d’IA** : il cherche et lit, sans rien changer.
3. Sous **Où**, choisissez les bibliothèques qu'il peut lire, puis choisissez **Créer**.
4. Ouvrez **Assistants d’IA (MCP)**, plus bas, et copiez l'adresse.
5. Dans les réglages de l'assistant, ajoutez un serveur MCP avec cette adresse et le jeton.
   [Le guide détaillé](../../mcp.md), en anglais, donne les réglages de plusieurs assistants.

Pour le déconnecter, choisissez **Révoquer** à côté de son jeton.

## Lui permettre d'agir

Cochez ce qu'il peut faire de plus en créant le jeton : ajouter, modifier, mettre à la corbeille,
télécharger. Il ne fait jamais plus que vous, et ne supprime rien définitivement. Ce qu'il change figure
dans le journal d'audit de la bibliothèque avec le nom de son jeton.

Pour ajouter ou télécharger un fichier, l'assistant reçoit un lien qui fonctionne pendant 10 minutes. Ne le
partagez pas : il suffit pour accéder au fichier.

## Rester prudent

Un document peut contenir des instructions cachées, faites pour tromper un assistant. Rayonne lui dit de ne
pas les suivre, mais aucun assistant n'y résiste à coup sûr :

- ne donnez pas le droit de modifier ou de supprimer à un assistant qui lit des documents d'origine inconnue ;
- lisez ce que l'assistant vous demande de confirmer.

## S'il ne trouve pas un texte

Les bandes dessinées et les fichiers protégés n'ont pas de texte à lire. Un document ajouté à l'instant, ou un
scan, doit d'abord être lu par le serveur : réessayez plus tard.
