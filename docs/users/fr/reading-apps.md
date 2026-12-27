# Lire avec une application

KOReader, Moon+ Reader et les autres applications qui connaissent les catalogues OPDS
peuvent parcourir vos bibliothèques et y prendre des livres.

1. Ouvrez les **Préférences**. Sous **Jetons d’API**, donnez un nom au jeton, par exemple
   « Liseuse ». Laissez **Application de lecture** comme usage, puis choisissez **Créer**.
2. Copiez le jeton : il n'est affiché qu'une fois.
3. Dans l'application, ajoutez un catalogue OPDS avec :
   - l'adresse affichée sous **Lire avec une application (OPDS)** ;
   - n'importe quel nom d'utilisateur ;
   - le jeton comme mot de passe. Celui de votre compte n'est pas accepté.

L'application ne propose que les livres que vous avez le droit de télécharger.

Créez un jeton par appareil. Si vous en perdez un, choisissez **Révoquer** à côté de
son jeton : les autres continuent de fonctionner.

## Choisir ce que permet un jeton

Un jeton permet aussi à un programme d'utiliser l'API, décrite à l'adresse `/api/docs` de
votre serveur. Ne lui donnez que le nécessaire :

- **Usage** propose des choix tout prêts : **Lecture seule**, **Application de lecture** et
  **Gestion des documents**. Vous pouvez ensuite cocher ou décocher chaque droit.
  **Supprimer définitivement** n'est jamais coché à votre place.
- **Où** : décochez **Toutes mes bibliothèques, même à venir** pour en choisir certaines.
- **Fin** : le jeton cesse alors de fonctionner tout seul. Un message vous prévient une
  semaine avant.

Un jeton ne permet jamais plus que ce que vous pouvez faire vous-même. **Réduire** retire des
droits à un jeton. Pour en donner plus, créez-en un autre.

**Accès complet** signale un jeton créé avant que ces choix existent. Remplacez-le par un
autre.

Ne partagez pas vos jetons : qui en possède un peut faire tout ce qu'il permet.
