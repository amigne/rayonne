# Résoudre un problème

Commencez par regarder l'état des services et leurs messages :

```bash
docker compose ps -a
docker compose logs --tail 100 app worker
```

`http://localhost:8080/api/health` indique si le serveur et sa base de données répondent.

| Problème | Que faire |
|---|---|
| Rayonne ne démarre pas, et demande `RAYONNE_MASTER_KEY` | Ajoutez la clé à `.env`. Remettez **la même** si des livres sont déjà enregistrés |
| Rayonne ne démarre pas, et dit que `RAYONNE_MASTER_KEY` n'est pas la clé de cette base (« is not the key of this database ») | Rien n'a été modifié. Remettez la clé utilisée jusqu'ici ; après une restauration, celle de la sauvegarde. Retrouvez-la, ou utilisez la [clé de récupération](../../encryption.md#recover-files-after-losing-the-master-key) |
| Un invité ne reçoit rien | Vérifiez **Serveur d’e-mail** et les messages de `app`. En attendant, transmettez-lui le lien affiché |
| Les codes de double authentification sont toujours refusés | Réglez l'heure du serveur et celle du téléphone |
| Quelqu'un a oublié son mot de passe | Donnez-lui un [lien de mot de passe](admin-accounts.md#gérer-les-comptes) |
| Le seul administrateur a oublié le sien | Voir [plus bas](#revenir-sans-mot-de-passe) |
| Quelqu'un a perdu son téléphone et ses codes de secours | Voir [plus bas](#désactiver-la-double-authentification-de-quelquun) |
| Un gros fichier est refusé | Vérifiez la limite de votre proxy. Celle de Rayonne est de 200 Mo, et peut être [changée](../../uploads.md#large-files) (en anglais). Les imports depuis Calibre n'en ont pas |
| Un PDF ne s'ouvre pas, et un message parle d'une mise à jour | Choisissez **Recharger la page** : elle avait été ouverte avant la mise à jour du serveur |
| « Le lecteur de PDF n'a pas pu être chargé » | Une extension du navigateur bloque peut-être le lecteur : autorisez votre serveur, puis choisissez **Réessayer**. La console du navigateur donne la raison |
| « Le serveur a répondu 502, sans explication » | La réponse vient sans doute de votre proxy : regardez ses messages, et l'état de `app` |
| La recherche ne trouve pas un nouveau livre | Attendez la fin de l'indexation, visible dans **Gérer**, puis **Indexation** |
| Un PDF n'a pas de texte | Il contient sans doute des images de pages : voyez **Documents numérisés**, dans **Gérer** |

## Revenir sans mot de passe

Quand aucun autre administrateur ne peut aider, le serveur donne lui-même le lien. Remplacez
l'adresse, puis lancez :

```bash
docker compose exec app rayonne password-link ada@example.org
```

Ouvrez le lien dans les 24 heures, et choisissez un mot de passe. Il ne sert qu'une fois.

## Désactiver la double authentification de quelqu'un

Vérifiez d'abord que la demande vient bien de cette personne. Remplacez l'adresse, puis
lancez :

```bash
docker compose exec db psql -U rayonne -c \
  "UPDATE users SET totp_secret = NULL, totp_last_step = NULL WHERE email = 'ada@example.org'"
```

La réponse `UPDATE 1` confirme le changement. La personne se connecte ensuite avec son
seul mot de passe, et peut réactiver la double authentification.

## Signaler un défaut

Ouvrez une [issue](https://github.com/amigne/rayonne/issues), sans mot de passe, clé ni
adresse. Pour une faille de sécurité, utilisez plutôt
[le formulaire privé](https://github.com/amigne/rayonne/security/advisories/new).
