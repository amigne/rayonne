# Utiliser vos bibliothèques avec un assistant d'IA

Un assistant comme Claude peut chercher dans vos documents, en lire des passages et répondre en citant la
page : « Lesquels de mes livres parlent des marées ? », « Résume le troisième chapitre ». Si vous le
permettez, il peut aussi ajouter des documents ou corriger des fiches.

## Avant de commencer

- Ce que l'assistant lit est envoyé à l'entreprise qui le fournit. Il s'agit des titres, des fiches et du
  texte des pages. Seul un modèle qui fonctionne sur votre ordinateur les garde chez vous.
- Un assistant en ligne ne peut joindre que les serveurs accessibles depuis Internet.
- La connexion sans jeton demande que l'administrateur ait indiqué
  [l'adresse publique du serveur](admin-installation.md).

## Connecter l'assistant

1. Ouvrez les **Préférences**, puis **Assistants d’IA (MCP)** sous les jetons, et copiez l'adresse.
2. Dans les réglages de l'assistant, ajoutez un serveur MCP, parfois appelé connecteur, avec cette adresse.
3. Une page de Rayonne s'ouvre. Connectez-vous si elle le demande.
4. Vérifiez le site qui présente l'assistant et celui qui recevra la réponse. Le nom, lui, n'est pas vérifié :
   n'acceptez que si vous venez de demander cette connexion.
5. Choisissez les bibliothèques, ce que l'assistant peut faire et la fin de la connexion, puis choisissez
   **Connecter**.

Au départ, il cherche et lit, sans rien changer. Ce qui est sous **À accorder avec prudence** n'est jamais coché
d'avance, même si l'assistant le demande.

La connexion dure tant que l'assistant s'en sert au moins une fois tous les 90 jours, ou jusqu'à la fin que vous
avez choisie. Pour l'arrêter, choisissez **Déconnecter** sous **Assistants connectés**, dans les
**Préférences**. **Réduire** lui retire des droits. Pour lui en donner d'autres, connectez-le de nouveau, puis
déconnectez l'ancienne connexion.

## Le connecter avec un jeton

Certains assistants demandent un jeton :

1. Ouvrez les **Préférences**. Sous **Jetons d’API**, donnez au jeton le nom de l'assistant.
2. Choisissez l'**Usage** **Assistant d’IA** : il cherche et lit, sans rien changer.
3. Sous **Où**, choisissez les bibliothèques qu'il peut lire, puis choisissez **Créer**.
4. Dans les réglages de l'assistant, ajoutez un serveur MCP avec cette adresse et le jeton.
   [Le guide détaillé](../../mcp.md), en anglais, donne les réglages de plusieurs assistants.

Pour le déconnecter, choisissez **Révoquer** à côté de son jeton.

## Lui permettre d'agir

Cochez ce qu'il peut faire de plus en le connectant, ou en créant le jeton : ajouter, modifier, mettre à la corbeille,
télécharger. Il ne fait jamais plus que vous, et ne supprime rien définitivement. Ce qu'il change figure
dans le journal d'audit de la bibliothèque avec son nom.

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
