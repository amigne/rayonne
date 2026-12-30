# Comptes et inscriptions

- [Envoyer des e-mails](#envoyer-des-e-mails)
- [Inviter](#inviter)
- [Ouvrir les inscriptions](#ouvrir-les-inscriptions)
- [Gérer les comptes](#gérer-les-comptes)
- [Journal d'audit](#journal-daudit)

Tout se trouve dans le menu du compte, sous **Administration**, dans des onglets.

![La page d'administration : ses onglets à gauche, et le formulaire d'invitation](images/administration.png)

## Envoyer des e-mails

Les invitations partent par votre serveur d'e-mail. Sous **Serveur d’e-mail**, donnez
l'hôte, le port, l'identifiant, le mot de passe et l'expéditeur. Le mot de passe est
chiffré, et n'est plus jamais affiché. **Supprimer le mot de passe** le retire, pour un
serveur qui n'en demande pas.

Le port décide du chiffrement : dès le début de la connexion avec 465, par STARTTLS avec les
autres, dont 587, utilisé si vous n'en donnez pas.

Sans serveur d'e-mail, ou si l'e-mail n'est pas parti, transmettez vous-même le lien affiché
après chaque invitation.

## Inviter

Sous **Invitations**, donnez l'adresse de la personne. Vous pouvez lui ouvrir tout de
suite une bibliothèque, avec un rôle, si vous en êtes l'administrateur. Choisissez
**Inviter**.

Le lien sert une fois, pendant sept jours. Une nouvelle invitation à la même adresse
remplace la précédente. Une personne qui a déjà un compte n'a pas besoin d'invitation :
[partagez-lui une bibliothèque](libraries.md#la-partager).

Sous **Comptes**, **Invitations en attente** liste celles que personne n'a encore acceptées, avec
leurs droits, leur auteur et leur fin. Pour en reprendre une, choisissez **Annuler**, puis
**Annuler l’invitation** : son lien cesse aussitôt de fonctionner.

**Admin global** permet de gérer le serveur : comptes, invitations et réglages. Il ne
donne aucun droit sur les bibliothèques des autres : seuls leurs administrateurs
[les partagent](libraries.md#la-partager).

## Ouvrir les inscriptions

Au départ, seules les personnes invitées peuvent créer un compte. Sous **Inscription**,
**Permettre à chacun de créer son compte** permet à tous ceux qui atteignent le serveur de s'inscrire. Ils ne
voient aucune bibliothèque existante, mais peuvent créer les leurs et y envoyer des
fichiers.

Les adresses ne sont pas vérifiées : quelqu'un peut s'inscrire avec l'adresse d'une autre personne.
Avant de partager une bibliothèque avec une adresse que vous n'avez pas invitée, demandez à la
personne si ce compte est bien le sien.

Si le serveur est accessible depuis Internet, activez aussi **Demander un captcha (Cloudflare Turnstile)**, avec les
deux clés d'un widget de votre compte Cloudflare.

## Gérer les comptes

Sous **Comptes**, **Modifier** change le nom, l'adresse et les droits
d'une personne. Vous pouvez aussi :

- **Créer un lien de mot de passe**, pour quelqu'un qui a oublié le sien. Vérifiez d'abord que
  la demande vient bien de cette personne. Le lien part par e-mail si vous avez réglé un
  serveur d'e-mail ; sinon, transmettez-le vous-même. Il sert une fois, pendant 24 heures, et
  un nouveau le remplace. Vous ne connaissez jamais le mot de passe ;
- **Désactiver** : la personne ne peut plus se connecter, et ses jetons d'API sont
  refusés, mais rien n'est effacé. **Réactiver** lui rend tout. D'ici là, personne ne
  peut partager ou gérer les bibliothèques qu'elle est seule à administrer : l'écran en donne
  la liste et demande confirmation ;
- **Supprimer le compte** : ses annotations, ses notes et ses autres données personnelles sont
  effacées, ainsi que les bibliothèques qu'elle est seule à administrer. L'écran liste
  ces bibliothèques et les personnes qui en perdront l'accès. Pour en garder une,
  demandez d'abord à son propriétaire de lui donner un autre administrateur.

## Journal d'audit

**Journal d’audit** liste les connexions et les changements de comptes, d'accès,
de réglages et de livres. Il ne dit pas ce que les personnes lisent, annotent ou notent.
Les entrées sont conservées un an.
