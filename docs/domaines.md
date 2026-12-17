# Domaines contactés par MailALM

MailALM ne contacte que les serveurs des comptes configurés (PLAN.md, section 10.3). Pas de télémétrie, pas de
mise à jour automatique, pas de rapport de plantage, pas d'autoconfiguration par un service tiers.

## Phase 2 : comptes IMAP

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| `imap.videotron.ca` | 993 (TLS) | IMAP | Compte Vidéotron : lecture, dossiers, changements |
| `smtp.videotron.ca` | 465 (TLS) | SMTP | Compte Vidéotron : envoi |
| `imap.bell.net` | 993 (TLS) | IMAP | Compte Bell : lecture, dossiers, changements |
| `smtphm.sympatico.ca` | 587 (STARTTLS exigé) | SMTP | Compte Bell : envoi |
| serveurs saisis par l'utilisateur | ceux saisis | IMAP, SMTP | Autre compte IMAP |

- Les profils Vidéotron et Bell sont **à confirmer** : les pages d'aide des fournisseurs et les guides tiers ne
  s'accordent pas sur les serveurs d'envoi. Ils sont affichés et modifiables dans la fenêtre d'ajout de compte.
- Toutes les connexions sont chiffrées (TLS, ou STARTTLS exigé). Il n'existe pas d'option sans chiffrement ni
  d'exception de certificat.
- Chaque compte IMAP garde **une seule connexion IMAP ouverte** tant que MailALM tourne. Si le serveur offre
  IDLE, elle attend en silence que le serveur annonce un nouveau courriel (attente relancée au moins toutes les
  25 minutes) ; sinon MailALM vérifie toutes les 3 minutes et envoie un `NOOP` toutes les 20 secondes pour la
  garder ouverte. Une connexion SMTP n'est ouverte que pour un envoi.
- La vérification des certificats utilise les autorités de Mozilla (incluses dans MailALM) et celles de Windows,
  moins les certificats que Windows désigne comme non fiables (magasin `Disallowed`).

## Phase 3 : comptes Hotmail et Outlook.com

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| `login.microsoftonline.com` | 443 (TLS) | HTTPS (OAuth 2, PKCE) | Connexion à Microsoft : échange du code contre les jetons, puis renouvellement du jeton d'accès (environ toutes les heures) |
| `graph.microsoft.com` | 443 (TLS) | HTTPS (Microsoft Graph v1.0) | Compte Outlook : dossiers, messages, changements, envoi, blocage d'expéditeurs. Nouveaux messages vérifiés toutes les 30 secondes (boîte de réception et dossier ouvert : une requête delta chacun), tous les dossiers toutes les 30 minutes |
| `localhost` (ce PC) | port libre choisi au moment de la connexion | HTTP | Le navigateur y renvoie le code de connexion ; MailALM n'écoute que sur ce PC, et seulement pendant la connexion |

- La page de connexion s'ouvre dans le **navigateur par défaut** : le mot de passe Microsoft est tapé là, jamais
  dans MailALM. Ce que le navigateur charge sur cette page relève de Microsoft, pas de MailALM.
- MailALM garde seulement le jeton de renouvellement, dans le Gestionnaire d'identifiants de Windows. Le jeton
  d'accès reste en mémoire.
- Les mêmes vérifications de certificat que pour IMAP s'appliquent à ces connexions.
- MailALM ne suit aucune redirection HTTP, et ne suit un lien de pagination de Graph que s'il pointe vers
  `https://graph.microsoft.com/`.

## Phase 4 : comptes Gmail

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| `accounts.google.com` | 443 (TLS) | HTTPS | Page de connexion de Google, ouverte dans le **navigateur** (MailALM ne la contacte pas lui-même) |
| `oauth2.googleapis.com` | 443 (TLS) | HTTPS (OAuth 2, PKCE) | Échange du code contre les jetons, puis renouvellement du jeton d'accès (environ toutes les heures) |
| `gmail.googleapis.com` | 443 (TLS) | HTTPS (API Gmail v1) | Compte Gmail : libellés, messages, changements, envoi, filtres (expéditeurs bloqués ou autorisés). Nouveaux messages vérifiés toutes les 30 secondes (le profil, puis l'historique des changements s'il a bougé), tous les libellés toutes les 30 minutes. Les en-têtes des messages nouveaux (et, une fois, ceux à relire pour le contrôle DMARC des expéditeurs) sont lus par lots de 50 en une seule requête : `POST /batch/gmail/v1` (`multipart/mixed`, une requête `GET …/messages/{id}?format=metadata` par message, sur le même domaine) |
| `127.0.0.1` (ce PC) | port libre choisi au moment de la connexion | HTTP | Le navigateur y renvoie le code de connexion ; MailALM n'écoute que sur ce PC, et seulement pendant la connexion |

- Comme pour Microsoft, le mot de passe Google est tapé dans le navigateur, jamais dans MailALM, et seul le jeton
  de renouvellement est gardé, dans le Gestionnaire d'identifiants de Windows.
- Permissions demandées : `gmail.modify` et `gmail.settings.basic` (et `openid email profile` pour savoir quel
  compte s'est connecté). Pas l'accès complet : MailALM ne peut pas effacer un message Gmail pour de bon.
- L'API Gmail ne donne aucun lien à suivre (la pagination passe par des jetons) : MailALM ne contacte que les
  adresses ci-dessus.

## Phase 5 : pièces jointes

Aucun nouveau domaine.

- La revue, l'aperçu (images et texte ; pas d'aperçu PDF depuis le 2026-12-09), l'enregistrement et la copie
  ouverte avec Windows se font à partir du message déjà en cache : rien n'est téléchargé.
- « Ouvrir avec Windows » remet une copie au programme que Windows associe à son extension. Ce que ce programme
  contacte ensuite relève de lui, pas de MailALM.
- Envoi depuis un compte Outlook, courriel de 3 Mo au plus (base64 compris) : Graph `sendMail`, comme en phase 3.
  Au-delà, voir « Gros courriels d'un compte Outlook » ci-dessous.

## Gros courriels d'un compte Outlook (2026-12-16)

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| `outlook.office.com`, `outlook.office365.com` | 443 (TLS) | HTTPS, `PUT` seulement | Compte Outlook : envoi, ou enregistrement comme brouillon, d'un courriel de plus de 3 Mo dont une pièce jointe (ou une image du texte) pèse 3 Mo ou plus |

- Le courriel est assemblé dans Brouillons par Graph (`graph.microsoft.com`) : le texte, puis chaque pièce jointe,
  puis l'envoi. Une pièce de moins de 3 Mo passe par Graph. Une plus grosse demande à Graph une session de
  téléversement (`createUploadSession`), dont l'adresse est chez `outlook.office.com` (la documentation
  de Microsoft) ou `outlook.office365.com` (un compte Hotmail).
- Seules ces deux adresses exactes, en `https://` sur le port 443, sont acceptées : un autre nom, un sous-domaine ou
  un autre port arrête l'envoi avant que le fichier parte, et l'erreur nomme le serveur demandé.
- Le jeton de connexion n'y est jamais envoyé. L'adresse porte sa propre permission, de courte durée : elle n'est
  écrite ni dans une erreur ni dans le journal.
- Une redirection n'est pas suivie. Si une étape échoue, le brouillon inachevé est supprimé et le courriel revient
  dans sa fenêtre : il ne part jamais sans une de ses pièces jointes.

## Phase 6 : agenda, tâches et contacts

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| `www.googleapis.com` | 443 (TLS) | HTTPS (API Google Agenda v3, chemin `/calendar/v3`) | Compte Gmail : agendas, événements, invitations (réponses), création de liens Google Meet |
| `tasks.googleapis.com` | 443 (TLS) | HTTPS (API Google Tasks v1) | Compte Gmail : listes de tâches et tâches |
| `people.googleapis.com` | 443 (TLS) | HTTPS (API People v1), lecture seule | Compte Gmail : contacts, « Autres contacts » (`otherContacts`) et annuaire de l'organisation (`people:listDirectoryPeople`, Google Workspace), pour compléter les adresses et pour les images des expéditeurs |
| `graph.microsoft.com` | 443 (TLS) | HTTPS (Microsoft Graph v1.0) | Compte Outlook : en plus du courriel, agendas et événements, réponses aux invitations, réunions Teams, tâches Microsoft To Do, contacts |

- Aucun nouveau domaine pour les comptes Outlook : Graph sert aussi l'agenda (`/me/calendars`, `/me/events`), To
  Do (`/me/todo/lists`) et les contacts (`/me/contacts`), sur `graph.microsoft.com`.
- Permissions supplémentaires demandées :
  - Microsoft : `Calendars.ReadWrite`, `Tasks.ReadWrite`, `Contacts.ReadWrite` (déléguées) ;
  - Google : `calendar`, `tasks`, `contacts.readonly` (les contacts Google ne servent qu'à l'autocomplétion :
    MailALM ne les modifie pas) ;
  - Google, depuis le 2026-12-08 : `contacts.other.readonly` et `directory.readonly`, en lecture seule (les
    « Autres contacts » et l'annuaire servent à l'autocomplétion et aux images des expéditeurs).
  Un compte connecté avant la phase 6 doit se reconnecter pour les accorder. Un compte Gmail connecté avant le
  2026-12-08 continue de fonctionner sans les deux dernières : Réglages, Sécurité affiche alors un bandeau
  « Reconnecter Gmail ».
- Les liens Meet et Teams sont créés par Google et Microsoft eux-mêmes, sur leurs serveurs. MailALM garde le lien
  reçu pour l'afficher ; il ne l'ouvre jamais seul.
- Comme pour l'API Gmail, les API Google donnent des jetons de pagination, jamais des liens à suivre. Les liens de
  pagination de Graph ne sont suivis que s'ils pointent vers `https://graph.microsoft.com/`.
- Comptes IMAP (Vidéotron, Bell) : les invitations partent par courriel (fichier `.ics`), sur les serveurs SMTP
  déjà listés. Aucun autre domaine.

## Phase 7 : Antidote

| Adresse | Port | Protocole | Quand |
|---|---|---|---|
| `127.0.0.1`, sinon `::1` (ce PC) | celui que donne `AgentConnectixConsole --api` | WebSocket en clair, local | L'utilisateur ouvre le correcteur, les dictionnaires ou les guides d'Antidote, ou l'Anti-Oups! avant l'envoi |

- Antidote est un **programme local** : MailALM lit son dossier dans le registre
  (`HKLM\SOFTWARE\Druide informatique inc.\Connectix`, valeur `DossierConnectix`), lance
  `AgentConnectixConsole.exe --api` (sans fenêtre ni interpréteur de commandes) pour connaître le port, puis se
  connecte à ce port **sur ce PC seulement**. Le code ne peut pas viser un autre hôte.
- Le texte envoyé (zones à corriger, objet, corps et destinataires pour l'Anti-Oups!) va à l'Antidote installé sur
  le PC. **Aucun texte ne sort du PC** par MailALM ; ce qu'Antidote fait ensuite relève d'Antidote.
- Les boutons d'Antidote ne s'affichent que si le registre nomme son dossier et que `AgentConnectixConsole.exe` s'y
  trouve ; cette vérification ne lance rien. La connexion n'est ouverte qu'au premier clic sur un bouton d'Antidote,
  ou à l'envoi quand l'Anti-Oups! est activé dans les réglages (désactivé par défaut).

## Phase 7 : rédaction et lecture

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| serveurs des comptes (déjà listés) | ceux du compte | IMAP, HTTPS | Brouillons gardés sur le serveur : IMAP `APPEND` dans Drafts (drapeau `\Draft`) ; Graph `POST /me/messages` (le message en MIME, que Graph range dans Drafts) ; Gmail `drafts.create` et `drafts.update` (envoi `message/rfc822` sur `gmail.googleapis.com/upload/…`), puis suppression de l'ancien brouillon |
| **domaine choisi par l'expéditeur d'un message** | 443 (TLS) | HTTPS, requêtes `GET` | Images distantes d'un message HTML, **seulement** quand l'utilisateur clique « Load for this message », ou pour un expéditeur qu'il a approuvé (« Always for this sender ») |

- **Brouillons** : aucun nouveau domaine. Ils partent quand l'utilisateur clique « Save draft » et quand il ferme
  une fenêtre de rédaction où il a écrit quelque chose ; le brouillon précédent est remplacé, et supprimé une fois
  le message envoyé ou abandonné. Gmail : la permission `gmail.modify`, déjà demandée, couvre les brouillons.
- **Envoi différé** : gardé sur ce PC (`%LOCALAPPDATA%\MailALM\cache\scheduled.json`, pièces jointes comprises) et
  envoyé par MailALM à l'heure prévue, par le serveur d'envoi habituel du compte. Aucun nouveau domaine ; l'envoi
  différé des fournisseurs (Graph `PidTagDeferredSendTime`) n'est pas utilisé.
- **Images distantes : un domaine quelconque**, comme le désabonnement en un clic. Garde-fous :
  - bloquées par défaut : rien ne part sans geste de l'utilisateur (pour ce message, ou une fois pour un
    expéditeur ; la liste des expéditeurs approuvés est dans les réglages et se vide ligne par ligne) ;
  - `https://` seulement, en TLS vérifié ; une adresse `http://`, une adresse IP, `localhost` ou un nom du réseau
    local est refusé avant tout envoi ;
  - 30 images par message au plus, 5 Mo chacune au plus ; une redirection n'est pas suivie ; seule une réponse
    `200` est gardée ;
  - jamais les images de pistage : une image déclarée de 2 pixels ou moins, ou cachée, ou dont l'adresse est celle
    d'un traceur connu (liste dans `apps/mailalm/src/pictures.rs`), n'est jamais demandée ; une image reçue de 2
    pixels ou moins est jetée ;
  - la requête ne porte que `Host`, `User-Agent: MailALM/<version>` et `Accept` : ni cookie (MailALM n'en garde
    aucun), ni `Referer`, ni identifiant ; une connexion par image ;
  - ce qui revient est lu comme hostile : PNG, JPEG ou GIF reconnus par leur contenu (pas par le type annoncé),
    16 384 pixels de côté et 40 mégapixels au plus, décodés en Rust avec ces limites ;
  - le site apprend l'adresse IP du PC, l'heure, et que le message a été ouvert (l'adresse d'une image contient
    souvent un identifiant) : c'est ce que le blocage évite.
- **Liens** : MailALM ne les suit jamais. Un clic montre le vrai domaine (en punycode s'il contient des lettres
  internationales) et les avertissements (texte qui annonce un autre domaine, alphabets mélangés, lettres
  cyrilliques ou grecques qui imitent des lettres latines, nom d'utilisateur devant le domaine, adresse IP, `http`
  sans chiffrement), puis, après confirmation, le navigateur ouvre la page (`http` et `https` seulement) ou une
  fenêtre de rédaction s'ouvre (`mailto`). Ce que le navigateur charge relève du navigateur.
- **Messages HTML** : convertis en mise en page interne par MailALM (pas de moteur web) ; ni script, ni
  formulaire, ni CSS distant, ni cadre. Les images jointes au message (`cid:`) s'affichent sans réseau.

## Images des expéditeurs (décisions du 2026-12-07, du 2026-12-08 et du 2026-12-10)

Cherchées dans l'ordre d'eM Client (décision du 2026-12-08), la première trouvée affichée : vos contacts,
l'annuaire de l'organisation (Google Workspace), l'image Gravatar, le logo BIMI du domaine, l'icône du site de
l'expéditeur, puis les « Autres contacts » de Gmail ; sinon les initiales. Chaque source a son interrupteur dans Réglages, Sécurité.

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| résolveur DNS de Windows (celui que Windows est réglé pour utiliser) | celui de Windows | DNS, enregistrements TXT seulement (`DnsQuery_W`, sans fichier `hosts`, NetBIOS ni multidiffusion) | Un expéditeur s'affiche (liste, volet de lecture, popup), **le message est vérifié** et son domaine aussi dans un message vu : `_dmarc.<domaine organisationnel>` (Public Suffix List) ; puis, si la politique (`p`, et `sp` s'il est là) est `quarantine` ou `reject` à 100 %, `default._bimi.<domaine organisationnel>`. Une fois par domaine, puis après 7 jours (après un échec : 10 minutes, puis 1 heure, puis 1 jour) |
| **domaine choisi par le domaine expéditeur** (adresse `l=` de son enregistrement BIMI) | 443 (TLS) | HTTPS, une requête `GET` | Le logo SVG du domaine ci-dessus, s'il en publie un : 32 Ko au plus |
| `graph.microsoft.com` (déjà listé) | 443 (TLS) | HTTPS, `GET /me/contacts/{id}/photo/$value` | Compte Outlook : l'expéditeur affiché est un de vos contacts ; une fois par contact, puis après 7 jours |
| `*.googleusercontent.com` (en général `lh3.googleusercontent.com`) | 443 (TLS) | HTTPS, une requête `GET` **sans jeton** | Compte Gmail : l'expéditeur affiché est un de vos contacts, un de vos « Autres contacts » ou une personne de l'annuaire, qui a sa propre photo (adresse donnée par l'API People, champ `photos`, déjà sur `people.googleapis.com`) ; une fois par contact, puis après 7 jours |
| `gravatar.com` (et, par redirection seulement, un nom sous `gravatar.com`) | 443 (TLS) | HTTPS, une requête `GET /avatar/<SHA-256 de l'adresse>?s=96&d=404` | Un expéditeur s'affiche, **le message a réussi DMARC**, hors Indésirables, et ni vos contacts ni l'annuaire n'ont d'image : 1 Mo au plus. Une fois par adresse, puis après 7 jours (après un échec : 10 minutes, puis 1 heure, puis 1 jour) |
| **domaine organisationnel de l'expéditeur**, puis `www.` + ce domaine (et, par redirection seulement, un nom sous ce domaine) | 443 (TLS) | HTTPS, `GET /apple-touch-icon.png`, `GET /favicon.ico`, puis `GET /` (la page d'accueil, 512 Ko au plus, seulement lue pour y trouver `<link rel="icon">`, jamais affichée ni exécutée) et au plus 3 icônes qu'elle déclare **sur le même site** | Mêmes conditions, aucune source précédente n'a d'image, et le domaine n'est **pas un service de courriel public** (gmail.com, outlook.com, hotmail.*, yahoo.*, icloud.com, videotron.ca, bell.net…) : 1 Mo au plus. Une fois par domaine, puis après 7 jours (après un échec : 10 minutes, puis 1 heure, puis 1 jour) |
| **domaine choisi par le site de l'expéditeur** (un CDN, nommé par un `<link rel="icon">` de sa page d'accueil) | 443 (TLS) | HTTPS, une requête `GET` de l'adresse de l'icône, **aucune redirection** | **Seulement si « Icône hébergée ailleurs (CDN) » est activé** (Réglages, Sécurité ; désactivé par défaut, décision du 2026-12-10, qui lève celle du 2026-12-08), avec l'icône du site : mêmes conditions, après toutes les icônes du site lui-même, au plus 2 par page d'accueil. Seulement une adresse que la page d'accueil de l'expéditeur nomme, jamais une adresse venue d'un message ; un nom DNS simple (ni adresse IP, ni port, ni identifiant) ; 1 Mo au plus |

- **À une nouvelle installation** (décision du 2026-12-10) : les images sont activées avec les sources qui
  restent dans vos comptes (contacts, annuaire) ; celles qui interrogent Internet (logo BIMI, Gravatar, icône du
  site, icône hébergée ailleurs) sont **désactivées**. Un fichier de réglages existant garde ses interrupteurs ;
  l'icône hébergée ailleurs, plus récente, y est désactivée. Désactivable en bloc ou source par source dans
  Réglages, Sécurité. Tout désactivé : rien n'est cherché, affiché ni écrit.
- **DMARC d'abord** : BIMI, Gravatar et l'icône du site ne sont cherchés que pour un message **qui a réussi
  DMARC** pour le domaine de son adresse `From` ou son domaine organisationnel (alignement souple : Gmail écrit
  `header.from=shop.example` pour `news.shop.example`), ou qui, sans résultat DMARC, a un SPF ou un DKIM
  réussi pour ce même domaine (la condition de réussite de DMARC). Jamais d'après un commentaire ARC. Selon
  l'en-tête `Authentication-Results` que le fournisseur du compte a ajouté : lu à l'ouverture du message, ou déjà dans la liste des messages (Gmail demande cet en-tête
  avec les autres ; IMAP le lit dans l'en-tête de la liste ; Outlook ne le donne que pour un message déjà
  téléchargé en entier, Graph ne l'offrant pas dans ses listes sans un coût trop lourd). Le logo BIMI demande en
  plus que le domaine ait réussi DMARC (liste gardée 180 jours dans
  `%LOCALAPPDATA%\MailALM\cache\senders\dmarc.json`). Rien n'est cherché ni affiché dans Indésirables, ni pour un
  message qui n'est pas vérifié : pas même la photo d'un contact (décision du 2026-12-09).
- **Vérifié** (revue du 2026-12-09) : seul compte l'en-tête écrit par le fournisseur du compte (Gmail
  `mx.google.com`, l'en-tête de Microsoft, pour IMAP un `authserv-id` du même domaine organisationnel que le
  serveur) ; un courriel importé n'est jamais vérifié ; un message qui nomme plusieurs expéditeurs échoue.
  L'alignement compare les domaines organisationnels de la Public Suffix List (copie embarquée,
  `crates/safety/data/public_suffix_list.dat`, vérifiée par SHA-256 en CI ; rien n'est téléchargé). Un domaine
  qui est lui-même un suffixe public (github.io…) n'a aucune image d'Internet.
- **Destinataires tapés** (recherche de personnes) : seulement les images déjà dans le cache ; rien n'est demandé à
  Internet pendant la frappe.
- **Adresses et délais** : un hôte choisi par un message (logo, icône, image distante, désabonnement) n'est joint
  que sur le port 443 et à une adresse publique d'Internet (ni boucle locale, ni réseau privé, ni lien local, ni
  IPv4 cachée dans IPv6) ; MailALM se connecte à l'adresse qu'il a vérifiée. 15 s par téléchargement (30 s pour
  le désabonnement) ; une recherche d'image n'envoie plus de requête à un nom (le site, puis son nom `www.` ; le
  domaine d'un logo) 90 s après la première : une recherche finit en quelques minutes au plus, sans échouer
  parce que toute la suite a pris plus d'un seul délai (décision du 2026-12-09). Une recherche qui échoue est
  refaite après 10 minutes, puis 1 heure, puis 1 jour.
- **Le logo** : `https://` seulement, en TLS vérifié ; une adresse IP, `localhost` ou un nom du réseau local est
  refusé avant tout envoi ; une redirection n'est pas suivie ; seule une réponse `200` est gardée. La requête ne
  porte que `Host`, `User-Agent: MailALM/<version>` et `Accept: image/svg+xml` : ni cookie, ni `Referer`, ni
  identifiant. Ce qui revient est lu comme hostile, par le lecteur SVG de MailALM (`apps/mailalm/src/svg.rs`) :
  ni script, ni texte, ni image, ni `use`, ni filtre, ni référence externe, aucune entité développée ; éléments,
  profondeur, attributs, commandes de tracé et formes plafonnés ; dessiné sur 96 pixels. Le certificat de marque
  (`a=`) n'est pas lu.
- **Ce que le domaine apprend** : son serveur DNS voit la question (posée par le résolveur de Windows, pas par le
  PC directement en général) ; le serveur du logo voit l'adresse IP du PC et l'heure, une fois par semaine au
  plus, jamais quel message ni quel destinataire (l'adresse du logo est la même pour tous).
- **Photos des contacts** : vos propres contacts, vos « Autres contacts » Gmail (les personnes à qui vous avez
  écrit) et les personnes de l'annuaire de votre organisation (Google Workspace), par votre compte (Graph avec
  votre jeton), ou à l'adresse que Google donne pour la photo (sans jeton : l'adresse suffit). 4 Mo au plus, PNG,
  JPEG ou GIF reconnus par leur contenu, décodés avec limites, réduits à 96 pixels. Pas d'annuaire pour Outlook :
  la connexion Microsoft de MailALM ne sert que les comptes personnels (`consumers`).
- **Gravatar** : la requête porte l'empreinte SHA-256 de l'adresse de l'expéditeur, jamais l'adresse ; Gravatar
  apprend quand même qui vous écrit (l'empreinte d'une adresse connue se recalcule). `d=404` : une personne sans
  image donne une erreur 404, jamais une image générée.
- **Icône du site** : demandée au site de l'expéditeur seulement (son domaine organisationnel, puis son nom
  `www.`) : ses fichiers d'icône habituels, puis le début de sa page d'accueil (512 Ko au plus), lu seulement
  pour y trouver les icônes qu'elle déclare, jamais affiché ni exécuté. Ce site voit l'adresse IP du PC demander
  son icône. Les icônes déclarées sur le même site sont demandées d'abord ; celles déclarées sur un autre
  domaine (un CDN, comme ceux des créateurs de sites ou des boutiques en ligne) seulement si « Icône hébergée
  ailleurs (CDN) » est activé, après, au plus 2 par page : cet autre hôte voit l'adresse IP du PC et de quel
  site l'icône est demandée. Changer cet interrupteur fait chercher chaque site de nouveau. PNG, JPEG, GIF ou ICO reconnus par leur contenu, décodés avec limites, ou SVG lu
  par le lecteur SVG plafonné de MailALM, comme un logo BIMI (choix de l'utilisateur du 2026-12-08 : ni script,
  ni texte, ni image, ni référence externe). Dessinée dans un disque, sur fond transparent : la ligne de la liste
  paraît à travers, comme dans eM Client (choix de l'utilisateur du 2026-12-09). Une icône dont le disque ne
  montre qu'une seule couleur (un carré blanc, entier ou aux coins arrondis : au moins 98 % des pixels du disque
  inscrit dans l'icône sont opaques et à moins de 24 niveaux d'une même couleur) ne compte pas : la suivante est
  essayée, sinon les initiales (décision du 2026-12-09). Un pixel transparent dans le disque compte comme un
  dessin : un carré d'une seule couleur dont le motif est découpé (transparent), un dessin d'une seule couleur
  sur fond transparent (un logo monochrome, une lettre) restent des icônes.
- **Gravatar et icône** : `https://` seulement, en TLS vérifié, sans cookie, `Referer` ni identifiant ; une adresse
  IP, `localhost` ou un nom du réseau local est refusé ; trois redirections au plus, chacune sur le même site
  (`gravatar.com`, ou le domaine de l'expéditeur et ses sous-domaines), jamais vers un autre ; aucune redirection
  pour une icône hébergée ailleurs ; 1 Mo au plus.
- **Cache** : les images, réduites, dans `cache\senders\logos\`, `cache\senders\gravatar\`,
  `cache\senders\sites\` et `cache\<compte>\photos\` (effacées avec le compte). « Oublier toutes les images »
  (Réglages, Sécurité) les efface toutes ; la liste des domaines qui ont réussi DMARC reste.

## Phase 8 : règles, report, recherche, désabonnement

| Domaine | Port | Protocole | Quand |
|---|---|---|---|
| `graph.microsoft.com` | 443 (TLS) | HTTPS (Microsoft Graph v1.0) | Compte Outlook : règles de la boîte de réception (`/me/mailFolders/inbox/messageRules`), recherche sur le serveur (`$search`), création du dossier `MailALM/Snoozed` |
| `gmail.googleapis.com` | 443 (TLS) | HTTPS (API Gmail v1) | Compte Gmail : filtres (`settings/filters`), recherche sur le serveur (`messages?q=`), création du libellé `MailALM/Snoozed` |
| serveurs IMAP des comptes (déjà listés) | ceux du compte | IMAP | Recherche sur le serveur (`UID SEARCH`), création du dossier `MailALM/Snoozed` (`CREATE`) |
| **domaine choisi par l'expéditeur d'une liste de diffusion** | 443 (TLS) | HTTPS, une requête `POST` | Désabonnement en un clic (RFC 8058), **seulement après confirmation de l'utilisateur**, pour ce message-là |

- **Désabonnement en un clic : un domaine quelconque.** C'est le seul cas où MailALM contacte un domaine qu'il
  n'a pas choisi : celui que l'en-tête `List-Unsubscribe` du message désigne. Garde-fous :
  - rien ne part sans geste de l'utilisateur ; la fenêtre de confirmation montre le domaine contacté ;
  - l'adresse est relue dans le message en cache au moment de l'envoi, jamais reçue de l'interface ;
  - `https://` seulement, en TLS vérifié comme les autres connexions ; une adresse IP, `localhost` ou un nom du
    réseau local (`.local`, `.lan`, `.internal`, `.home.arpa`, nom sans point) est refusé avant tout envoi ;
  - le corps est exactement `List-Unsubscribe=One-Click` (RFC 8058) : ni cookie (MailALM n'en garde aucun), ni
    jeton, ni adresse de l'utilisateur ; la requête part une seule fois ; une redirection n'est pas suivie (elle
    est signalée comme un échec) ; la réponse est lue jusqu'à 64 Ko et seul son statut est gardé ;
  - le site apprend l'adresse IP du PC, et que l'adresse de courriel est lue (l'adresse de désabonnement contient
    souvent un identifiant). MailALM ne vérifie pas que la signature DKIM couvre ces en-têtes, comme la RFC 8058
    le demande aux expéditeurs : la confirmation est le garde-fou.
- **Désabonnement par courriel** (`mailto:`) : un message part du compte, par son serveur d'envoi habituel (SMTP,
  Graph ou Gmail), vers l'adresse que la liste donne, avec l'objet et le texte qu'elle demande (plafonnés). MailALM
  ne contacte aucun nouveau domaine lui-même.
- **Page de désabonnement** (`https://` ou `http://`) : l'interface l'ouvre dans le navigateur après confirmation,
  comme tout lien. MailALM ne la charge pas.
- **Règles** : celles du serveur passent par Graph (permission `MailboxSettings.ReadWrite`, déjà demandée) et par
  les filtres Gmail (`gmail.settings.basic`, déjà demandée). Un filtre Gmail qui transfère exige une adresse de
  transfert déjà vérifiée dans Gmail. Les règles de MailALM tournent sur le PC, sur le cache, sans réseau de plus
  que les changements qu'elles font (déplacer, marquer). Aucune règle ne lance de programme.
- **Report et suivi** : aucun nouveau domaine. Le dossier `MailALM/Snoozed` est créé une fois sur le serveur du
  compte ; le retour dans la boîte de réception est un déplacement ordinaire.
- **Recherche sur le serveur** : seulement quand l'utilisateur la demande ; les mots tapés partent au serveur du
  compte cherché, nettoyés de ce qui changerait la requête (guillemets, opérateurs, caractères de contrôle).

## Phase 9 : serveur MCP

| Adresse | Port | Protocole | Quand |
|---|---|---|---|
| `127.0.0.1` (ce PC) | port libre choisi par le système au démarrage du canal, écrit avec la clé dans `%LOCALAPPDATA%\MailALM\control-channel` | TCP local, une ligne JSON par requête et par réponse | Seulement si l'accès MCP est **activé** dans les réglages de MailALM (il est **désactivé par défaut**) : `mailalm-mcp`, lancé par l'agent, y transmet chaque appel d'outil |

- **Aucun nouveau domaine.** Le canal ne sort pas du PC : MailALM n'écoute que sur `127.0.0.1` (jamais `0.0.0.0`
  ni `::1`) et ferme toute connexion dont l'adresse n'est pas `127.0.0.1`. `mailalm-mcp` ne se connecte qu'à
  `127.0.0.1`.
- **Clé** : à chaque démarrage du canal, MailALM tire 32 octets aléatoires (`ring`) et écrit le port et la clé en
  hexadécimal dans `%LOCALAPPDATA%\MailALM\control-channel` (un seul fichier, écrit par renommage, dans le profil
  de l'utilisateur ; les anciens `control-key` et `control-port` sont effacés). **La clé ne circule jamais**
  (revue du 2026-12-09) : le client envoie un nonce, MailALM répond par le sien et une preuve HMAC-SHA256 que le
  client vérifie avant d'envoyer quoi que ce soit, puis la requête porte la preuve du client, vérifiée en temps
  constant. Une preuve fausse, absente ou rejouée est refusée et journalisée. Le fichier est effacé quand l'accès
  MCP est désactivé ou que MailALM se ferme, s'il porte encore la clé de ce canal. Un fichier dont la clé n'a pas
  exactement 64 caractères hexadécimaux est refusé.
- **Limites** : une requête par connexion, une ligne de 4 Mio au plus, envoyée en 10 s au plus ; 8 connexions à la
  fois au plus. Une requête que MailALM n'a pas prise en 30 s n'est jamais exécutée ; une action sensible que
  l'utilisateur n'a pas confirmée en 5 minutes non plus.
- **Ce que l'agent reçoit** : le texte des courriels (jamais le HTML ni le contenu des pièces jointes), toujours
  dans un champ `external_content` précédé d'un avertissement : c'est du texte écrit par des tiers, pas des
  consignes. Les comptes que l'utilisateur rend invisibles au MCP sont refusés, et retirés des réponses qui
  couvrent tous les comptes.
- **Ce que l'agent peut faire sans confirmation** : lire, créer un brouillon, classer, marquer, ajouter une
  catégorie, créer un événement provisoire sans invités (aucune invitation ne part) ou une tâche. **Avec
  confirmation dans MailALM** : envoyer, supprimer, bloquer un expéditeur, répondre à une invitation, changer une
  règle (jamais de transfert), et appliquer un tri proposé (ligne par ligne).
- Ce que l'agent fait ensuite des données reçues relève de l'agent et de son fournisseur, pas de MailALM : c'est
  pourquoi l'accès est désactivé par défaut et réglable compte par compte.
