/** An assistant that the server knows without asking its site, which does not exist. */
export const assistant = {
  id: 'https://assistant.example/client.json',
  name: 'Helper',
  back: 'https://assistant.example/back',
};

export const documents = JSON.stringify({
  [assistant.id]: JSON.stringify({
    client_id: assistant.id,
    client_name: assistant.name,
    redirect_uris: [assistant.back],
  }),
});
