# Votre compte

- [Créer un compte](#créer-un-compte)
- [Préférences](#préférences)
- [Mot de passe et sessions](#mot-de-passe-et-sessions)
- [Double authentification](#double-authentification)
- [Exporter ce que vous avez écrit](#exporter-ce-que-vous-avez-écrit)

## Créer un compte

En général, un administrateur vous invite. Vous recevez un lien par e-mail :

1. Ouvrez-le dans les sept jours. Il ne sert qu'une fois.
2. Donnez votre nom et choisissez un mot de passe d'au moins 8 caractères.
3. Choisissez **Créer le compte**, puis connectez-vous avec votre adresse e-mail.

Si l'administrateur a ouvert les inscriptions, la page de connexion propose aussi
**Créer le compte**.

Vous avez oublié votre mot de passe ? Demandez un lien à votre administrateur : il permet
d'en [choisir un autre](#mot-de-passe-et-sessions), et vous gardez tout.

## Préférences

Ouvrez le menu du compte, le rond avec votre initiale en haut à droite, puis
**Préférences**.

- **Langue** : français ou anglais. Au départ, c'est celle de votre navigateur. Votre choix
  est conservé dans ce navigateur.
- **Nom affiché** : les autres membres d'une bibliothèque le voient à côté des avis
  que vous partagez. Seuls les administrateurs du serveur, et ceux des
  bibliothèques auxquelles vous avez accès, voient votre adresse e-mail.

Le bouton à gauche du menu change de thème : clair, sombre, ou celui de votre système.

## Mot de passe et sessions

Sous **Mot de passe et sessions**, dans les préférences :

- **Changer de mot de passe** demande le mot de passe actuel, puis deux fois le nouveau.
  Partout ailleurs où vous êtes connecté, il faudra vous reconnecter.
- **Fermer mes autres sessions** fait de même sans changer le mot de passe, par exemple si
  vous avez oublié de vous déconnecter d'un ordinateur partagé.

Vos jetons d'API et vos assistants gardent leur accès : révoquez-les dans leur propre liste
si nécessaire.

Le lien qu'un administrateur vous donne sert une fois, pendant 24 heures. Choisir un mot de
passe avec lui ferme toutes vos sessions. La double authentification reste active : il vous
faut toujours votre téléphone ou un code de secours.

## Double authentification

Avec elle, votre mot de passe ne suffit plus : il faut aussi un code donné par une
application de votre téléphone, comme Aegis, FreeOTP ou Google Authenticator.

1. Dans les préférences, sous **Double authentification**, choisissez **Activer** et
   donnez votre mot de passe.
2. Scannez le QR code avec l'application, ou copiez-y la clé.
3. Saisissez le code qu'elle affiche.
4. Gardez les dix **Codes de secours** en lieu sûr, ailleurs que sur votre téléphone. Ils
   ne seront plus affichés.

Vous avez perdu votre téléphone ? Après votre mot de passe, choisissez
**Appareil perdu ? Utiliser un code de secours**. Chaque code sert une fois. Désactivez ensuite la double
authentification et activez-la avec votre nouvel appareil.

Après cinq erreurs, la connexion est bloquée pendant 15 minutes.

## Exporter ce que vous avez écrit

**Exporter mes annotations, notes et critiques**, dans les préférences, télécharge tout ce que vous avez écrit dans
Rayonne. Choisissez Markdown pour lire ou imprimer, JSON pour un autre logiciel. Ce que vous avez écrit dans une
bibliothèque masquée n'y figure que pendant que vous l'affichez.
